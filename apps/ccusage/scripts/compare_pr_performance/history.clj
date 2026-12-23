(ns compare-pr-performance.history
  (:require [babashka.cli :as cli]
            [babashka.fs :as fs]
            [clojure.string :as str]
            [compare-pr-performance.benchmark :as benchmark]
            [compare-pr-performance.data :as data]
            [compare-pr-performance.report :as report]
            [compare-pr-performance.system :as system])
  (:import [java.nio.channels FileChannel]
           [java.nio.file OpenOption StandardOpenOption]))

(def history-spec
  {:fixture-dir {:ref "DIR" :desc "Claude fixture; pass with --codex-fixture-dir, or omit both to generate them"}
   :codex-fixture-dir {:ref "DIR" :desc "Codex fixture; pass with --fixture-dir"}
   :grok-fixture-dir {:ref "DIR" :desc "Grok fixture; optional with --fixture-dir"}
   :size-mib {:coerce :long :ref "N" :desc "Size of each generated fixture (default: the real-log size the generator profiles)"}
   :real {:coerce :boolean :desc "Also measure the logs this environment points at (default dirs, CLAUDE_CONFIG_DIR, CODEX_HOME)"}
   :runs {:coerce :long :default 5 :ref "N" :desc "Interleaved measured rounds; at least 3"}
   :warmup {:coerce :long :default 1 :ref "N"}
   :threshold {:coerce :double :default 0.1 :ref "RATIO" :desc "CPU-time and RSS change that counts as a regression"}
   :wall-threshold {:coerce :double :default 0.08 :ref "RATIO" :desc "Wall-time change that counts as a regression; 0.08 was measured at 11 rounds on the Linux CI runner, so raise it with fewer rounds or a busier machine"}
   :commands {:ref "LIST" :desc "Comma-separated report commands"}
   :cache-dir {:ref "DIR" :desc "Built binaries and generated fixtures (default: target/bench-history)"}
   :output {:ref "FILE"}
   :help {:alias :h :coerce :boolean}})

(defn local-logs-env []
  {:clean? false :vars (assoc system/report-vars "LOG_LEVEL" "0")})

(defn render-history-table
  [{:keys [command rounds]} variants limits]
  (let [rows (map-indexed
              (fn [index {:keys [label commit]}]
                (let [summary (benchmark/variant-summary rounds label)
                      previous (when (pos? index) (:label (nth variants (dec index))))
                      comparison (when previous (benchmark/compare-variants rounds previous label limits))]
                  (array-map "Ref" label "Commit" (if commit (str "`" (data/format-sha commit) "`") "-")
                             "CPU" (report/format-spread (:cpu summary) data/format-duration)
                             "Wall" (report/format-spread (:wall summary) data/format-duration)
                             "Peak RSS" (data/format-memory-size (get-in summary [:rss :median]))
                             "Wall vs prev" (if comparison (report/format-ratio-spread (:wall comparison)) "-")
                             "CPU vs prev" (if comparison (report/format-ratio-spread (:cpu comparison)) "-")
                             "RSS vs prev" (if comparison (report/format-ratio-spread (:rss comparison)) "-")
                             "Instructions vs prev" (if (:instructions comparison) (format "%.2f" (double (get-in comparison [:instructions :median]))) "-")
                             "Verdict" (if comparison (report/comparison-verdict comparison) "-"))))
              variants)
        rows (if (some #(not= "-" (get % "Instructions vs prev")) (rest rows))
               rows
               (map #(dissoc % "Instructions vs prev") rows))]
    (str "### `" command " --offline --json`\n\n" (report/table-md rows))))

(defn parse-history-cli [argv]
  (let [{:keys [args opts]} (cli/parse-args argv {:spec history-spec :restrict true})]
    (when-not (:help opts)
      (when (empty? args)
        (data/fail! "Pass at least one git ref or ccusage binary path" {:kind :invalid-cli}))
      (when-let [duplicates (seq (for [[ref n] (frequencies args) :when (> n 1)] ref))]
        (data/fail! (str "Each ref or binary may appear once: " (str/join ", " duplicates)) {:kind :invalid-cli}))
      (when (not= (some? (:fixture-dir opts)) (some? (:codex-fixture-dir opts)))
        (data/fail! "Pass --fixture-dir and --codex-fixture-dir together" {:kind :invalid-cli}))
      (when (and (:grok-fixture-dir opts) (not (:fixture-dir opts)))
        (data/fail! "Pass --grok-fixture-dir with --fixture-dir and --codex-fixture-dir" {:kind :invalid-cli}))
      (data/assert-sample-options opts))
    (assoc opts :refs (vec args))))

(defn history-help-text []
  (str "Usage: bench-history.bb [options] <ref|binary>...\n\n"
       "Builds each git ref in release mode (or takes an existing binary path), then runs every\n"
       "report command over the same fixture in interleaved rounds and compares each ref with the\n"
       "previous one.\n\n"
       (cli/format-opts {:spec history-spec})))

(defn repo-root [] (str/trim (:out (system/run-checked ["git" "rev-parse" "--show-toplevel"] {} "git rev-parse"))))

(defn resolve-commit [repo ref]
  (str/trim (:out (system/run-checked ["git" "rev-parse" "--verify" "--quiet" (str ref "^{commit}")] {:dir repo}
                               (str "Unknown git ref " ref)))))

(defn with-file-lock
  [file f]
  (fs/create-dirs (fs/parent file))
  (with-open [channel (FileChannel/open (fs/path file)
                                        (into-array OpenOption [StandardOpenOption/CREATE StandardOpenOption/WRITE]))]
    ;; NOTE(2026-11-10, #2061): Closing a FileChannel releases its locks. Keep the channel open until the cache write completes.
    (.lock channel)
    (f)))

(defn default-cache-dir [repo]
  (system/path repo "target" "bench-history"))

(defn build-key
  [commit]
  commit)

(defn nix-build!
  [checkout commit]
  (let [result (system/run-checked ["nix" "build" "--no-link" "--print-out-paths" (str checkout "#ccusage")]
                                   {} (str "nix build " (data/format-sha commit) "#ccusage"))
        outputs (->> (str/split-lines (:out result)) (map str/trim) (remove str/blank?))]
    (if-let [out (last outputs)]
      out
      (data/fail! (str "nix build " (data/format-sha commit) "#ccusage printed no output path")
                  {:kind :empty-build-output :commit commit}))))

(defn- build-commit-locked! [repo commit worktree bin]
  (when-not (fs/exists? bin)
    (when-not (fs/exists? worktree)
      (system/run-checked ["git" "worktree" "add" "--detach" "--quiet" worktree commit] {:dir repo} "git worktree add"))
    (system/run-checked ["git" "-C" worktree "checkout" "--detach" "--quiet" commit] {} "git checkout")
    (system/write-progress (str "building " (data/format-sha commit) " from " worktree "#ccusage"))
    (let [out (nix-build! worktree commit)
          source (system/path out "bin" "ccusage")]
      (when-not (fs/regular-file? source)
        (data/fail! (str "nix build " (data/format-sha commit) "#ccusage produced no bin/ccusage at " source)
                    {:kind :missing-binary :commit commit :output out}))
      (fs/create-dirs (fs/parent bin))
      (let [partial (str bin ".partial")]
        (fs/copy source partial {:copy-attributes true :replace-existing true})
        (fs/move partial bin {:atomic-move true :replace-existing true})))))

(defn build-commit!
  [repo cache commit worktree]
  (let [bin (system/path cache "bin" (build-key commit) "ccusage")]
    (when-not (fs/exists? bin)
      (with-file-lock (system/path cache "build.lock") #(build-commit-locked! repo commit worktree bin)))
    bin))

(defn resolve-variants
  [repo cache refs]
  (let [scratch (system/temp-dir "ccusage-bench-src.")
        worktree (system/path scratch "src")]
    (try
      (mapv (fn [ref]
              (if (fs/regular-file? ref)
                {:label ref :bin (system/expand ref)}
                (let [commit (resolve-commit repo ref)]
                  {:label ref :commit commit :bin (build-commit! repo cache commit worktree)})))
            refs)
      (finally
        (when (fs/exists? worktree)
          (system/run-process ["git" "worktree" "remove" "--force" worktree] {:dir repo}))
        (fs/delete-tree scratch)))))

(defn file-sha256 [file]
  (let [digest (java.security.MessageDigest/getInstance "SHA-256")]
    (format "%064x" (BigInteger. 1 (.digest digest (fs/read-all-bytes file))))))

(def codex-input-classes
  [{:name "archived sessions (`archived_sessions/`)" :pr "#1230"
    :commit "a9b12c43ac608d308bb4a2c5f5673dc6b9e530c1"
    :matches? #(re-matches #"archived_sessions/.+\.jsonl(\.zst)?" %)}
   {:name "zstd-compressed rollouts (`.jsonl.zst`)" :pr "#1890"
    :commit "44a3aa84e84cbc1afa40dab3f2849e03e9a9b054"
    :matches? #(re-matches #"(archived_sessions|sessions)/.+\.jsonl\.zst" %)}])

(defn codex-rollout-paths
  [codex-dir]
  (->> (file-seq (fs/file codex-dir))
       (filter fs/regular-file?)
       (map #(str/join "/" (map str (fs/relativize codex-dir %))))))

(defn reads-input-class?
  [repo {:keys [commit]} input-class]
  (and (some? commit)
       (zero? (:exit (system/run-process ["git" "merge-base" "--is-ancestor" (:commit input-class) commit] {:dir repo})))))

(defn- refs-text [variants] (str/join ", " (map #(str "`" (:label %) "`") variants)))

(defn codex-compatibility
  [reads? variants fixture-codex-dir]
  (let [skipped (into [] (keep (fn [input-class]
                               (when-let [refs (seq (remove #(reads? % input-class) variants))]
                                 (assoc input-class :refs refs))))
                      codex-input-classes)
        describe (fn [classes] (str/join "; " (map #(format "%s cannot read %s (added in %s)" (refs-text (:refs %)) (:name %) (:pr %)) classes)))]
    (cond
      (empty? skipped) {:layout "current" :skipped skipped}
      (nil? fixture-codex-dir)
      {:layout "legacy" :skipped skipped
       :note (str "Note: " (describe skipped) ". The Codex fixture therefore uses the legacy layout: every rollout "
                  "uncompressed under `sessions/`, which every ref reads in full.")}
      :else
      (let [files (codex-rollout-paths fixture-codex-dir)
            present (filter (fn [input-class] (some (:matches? input-class) files)) skipped)]
        (cond-> {:layout "custom" :skipped skipped}
          (seq present)
          (assoc :warning (str "⚠️ **Warning:** the custom Codex fixture contains input some refs skip: " (describe present)
                               ". Those refs read less input, so their Codex and unified rows are not comparable. "
                               "Omit both fixture options to get a fixture every ref reads.")))))))

(defn ensure-fixture!
  [repo cache size-mib layout]
  (let [generator (system/path repo "apps" "ccusage" "scripts" "generate-large-fixture.ts")
        dir (system/path cache "fixture" (str (or size-mib "profiled") "-" layout "-" (subs (file-sha256 generator) 0 12)))
        claude (system/path dir "claude") codex (system/path dir "codex") grok (system/path dir "grok") done (system/path dir ".complete")]
    (with-file-lock (str dir ".lock")
      #(when-not (fs/exists? done)
         (fs/delete-tree dir)
         (system/write-progress (str "generating " (if size-mib (str size-mib " MiB") "real-sized") " fixtures in " dir))
         (system/run-checked (into [generator "--output-dir" claude "--codex-output-dir" codex "--grok-output-dir" grok "--codex-layout" layout]
                            (when size-mib ["--size-mib" (str size-mib) "--codex-size-mib" (str size-mib) "--grok-size-mib" (str size-mib)]))
                      {:dir repo} "generate-large-fixture")
         (spit done "")))
    {:claude claude :codex codex :grok grok}))

(defn history-section [title variants env commands options]
  (str "## " title "\n\n"
       (str/join "\n\n" (map #(render-history-table (benchmark/measure-command variants % env (assoc options :title title))
                                                    variants options)
                             commands))
       "\n"))

(defn history-main [& argv]
  (let [options (parse-history-cli argv)]
    (if (:help options)
      (println (history-help-text))
      (let [repo (repo-root)
            cache (system/expand (or (:cache-dir options) (default-cache-dir repo)))
            commands (if (:commands options) (mapv str/trim (str/split (:commands options) #",")) data/default-commands)
            variants (resolve-variants repo cache (:refs options))
            custom-codex (some-> (:codex-fixture-dir options) system/expand)
            compatibility (codex-compatibility (partial reads-input-class? repo) variants custom-codex)
            fixture (if custom-codex
                      {:claude (system/expand (:fixture-dir options)) :codex custom-codex :grok (some-> (:grok-fixture-dir options) system/expand)}
                      (ensure-fixture! repo cache (:size-mib options) (:layout compatibility)))
            empty-home (system/temp-dir "ccusage-perf-home.")
            stats (fn [dir] (let [s (system/summarize-directory dir)] (format "%s, %d files" (data/format-data-size (:bytes s)) (:files s))))]
        (try
          (let [synthetic (history-section (str "Synthetic fixture (Claude " (stats (:claude fixture)) "; Codex " (stats (:codex fixture))
                                                (when (:grok fixture) (str "; Grok " (stats (:grok fixture)))) ")")
                                           variants (system/fixture-env (:claude fixture) (:codex fixture) (:grok fixture) (str empty-home)) commands options)
                real (when (:real options)
                       (history-section "Local logs" variants (local-logs-env) commands options))
                real-warning (when (and real (seq (:skipped compatibility)))
                               (str "⚠️ **Warning:** in local logs, "
                                    (str/join "; " (map #(format "%s skip %s" (refs-text (:refs %)) (:name %))
                                                       (:skipped compatibility)))
                                    ", so Codex and unified rows across those changes compare different input.\n\n"))
                report (str "# ccusage performance history\n\n"
                            (some-> (or (:warning compatibility) (:note compatibility)) (str "\n\n"))
                            (format "%d interleaved rounds after %d warmup rounds; cells show median (min–max); ratios are this ref / previous ref per round. "
                                    (:runs options) (:warmup options))
                            "\n\n" synthetic (when real (str "\n" real-warning real)))]
            (system/write-output! (:output options) report))
          (finally (fs/delete-tree empty-home)))))))
