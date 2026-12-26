# Environment Variables

ccusage reads environment variables for where each data source stores its logs, for log verbosity, for the certificates trusted by online pricing, and for terminal colors. Report options such as the timezone or offline mode have no environment variable; set them with [command-line options](/guide/cli-options) or a [configuration file](/guide/config-files).

## Agent Data Directories

ccusage detects supported data source files from conventional locations by default. Set these variables when your data lives somewhere else. Directory variables can be one directory or a comma-separated list of directories; `COPILOT_HOME`, `GROK_HOME`, `GOOSE_PATH_ROOT`, `ORCA_USER_DATA_PATH`, and `T3CODE_HOME` accept a single root, while `COPILOT_OTEL_FILE_EXPORTER_PATH` points at one explicit JSONL export file:

| Variable                          | Agent                  | Default                                                  |
| --------------------------------- | ---------------------- | -------------------------------------------------------- |
| `CLAUDE_CONFIG_DIR`               | Claude Code            | `~/.config/claude` and `~/.claude`                       |
| `CODEX_HOME`                      | Codex                  | `~/.codex`                                               |
| `OPENCODE_DATA_DIR`               | OpenCode               | `${XDG_DATA_HOME:-$HOME/.local/share}/opencode`          |
| `AMP_DATA_DIR`                    | Amp                    | `~/.local/share/amp`                                     |
| `DROID_SESSIONS_DIR`              | Droid                  | `~/.factory/sessions`                                    |
| `CODEBUFF_DATA_DIR`               | Codebuff               | `~/.config/manicode`                                     |
| `CLINE_DATA_DIR`                  | Cline                  | `~/.cline` and supported editor `globalStorage` roots    |
| `HERMES_HOME`                     | Hermes Agent           | `~/.hermes`                                              |
| `PI_AGENT_DIR`                    | pi-agent               | `~/.pi/agent/sessions`                                   |
| `GOOSE_PATH_ROOT`                 | Goose                  | Standard Goose data roots                                |
| `OPENCLAW_DIR`                    | OpenClaw               | `~/.openclaw`, `~/.clawdbot`, `~/.moltbot`, `~/.moldbot` |
| `KILO_DATA_DIR`                   | Kilo                   | `~/.local/share/kilo`                                    |
| `KIMI_DATA_DIR`                   | Kimi                   | `~/.kimi`, `~/.kimi-code`                                |
| `QWEN_DATA_DIR`                   | Qwen                   | `~/.qwen`                                                |
| `COPILOT_HOME`                    | Copilot CLI            | `~/.copilot`                                             |
| `COPILOT_OTEL_FILE_EXPORTER_PATH` | Copilot CLI            | Explicit `.jsonl` file                                   |
| `GEMINI_DATA_DIR`                 | Gemini CLI             | `~/.gemini/tmp`                                          |
| `ANTIGRAVITY_DATA_DIR`            | Antigravity            | [Default roots](/guide/antigravity/#data-source)         |
| `ORCA_USER_DATA_PATH`             | Antigravity in Orca    | [Orca's data folder](/guide/antigravity/#data-source)    |
| `T3CODE_HOME`                     | Antigravity in T3 Code | `~/.t3`                                                  |
| `GROK_HOME`                       | Grok Build CLI         | `~/.grok`                                                |
| `ZCODE_HOME`                      | ZCode                  | `~/.zcode`                                               |
| `DSH_HOME`                        | DeepSeek Harness       | `~/.dsh`                                                 |

Example:

```bash
export CODEX_HOME="/path/to/codex,/archive/codex,/path/to/codex-exec-jsonl"
export OPENCODE_DATA_DIR="/path/to/opencode,/archive/opencode"
export AMP_DATA_DIR="/path/to/amp,/archive/amp"
export DROID_SESSIONS_DIR="/path/to/factory/sessions,/archive/factory/sessions"
export CODEBUFF_DATA_DIR="/path/to/manicode,/archive/manicode"
export CLINE_DATA_DIR="/path/to/cline,/archive/cline"
export HERMES_HOME="/path/to/hermes,/archive/hermes"
export PI_AGENT_DIR="/path/to/pi/sessions,/archive/pi/sessions"
export GOOSE_PATH_ROOT="/path/to/goose"
export OPENCLAW_DIR="/path/to/openclaw,/archive/openclaw"
export KILO_DATA_DIR="/path/to/kilo,/archive/kilo"
export KIMI_DATA_DIR="/path/to/kimi,/archive/kimi"
export QWEN_DATA_DIR="/path/to/qwen,/archive/qwen"
export COPILOT_HOME="/path/to/copilot"
export COPILOT_OTEL_FILE_EXPORTER_PATH="/path/to/copilot-otel.jsonl"
export GEMINI_DATA_DIR="/path/to/gemini/tmp,/archive/gemini/tmp"
export ANTIGRAVITY_DATA_DIR="/path/to/antigravity,/archive/antigravity"
export GROK_HOME="/path/to/grok-home"
export ZCODE_HOME="/path/to/zcode-home,/archive/zcode-home"
export DSH_HOME="/path/to/dsh-home,/archive/dsh-home"
ccusage daily
```

For example, `GOOSE_PATH_ROOT="/path/to/goose"` reads `/path/to/goose/data/sessions/sessions.db`.

`ORCA_USER_DATA_PATH` and `T3CODE_HOME` are Orca's and T3 Code's own settings. ccusage reads the Antigravity conversations below them in addition to Orca's and T3 Code's default locations, and a non-empty `ANTIGRAVITY_DATA_DIR` replaces all of these roots.

```bash
unset ANTIGRAVITY_DATA_DIR
export ORCA_USER_DATA_PATH="/path/to/orca"
export T3CODE_HOME="/path/to/t3"
ccusage antigravity daily
```

For directory variables, a blank override falls back to the default locations, and an entry of `~` or starting with `~/` expands to the home directory. Other entries, including ones starting with `~\`, are used as written; `T3CODE_HOME` is the exception and also expands `~\`, as [T3 Code does](/guide/antigravity/#data-source). Empty list entries, directories that do not exist, and missing explicit files are skipped. Canonical duplicates of these directory roots are read once. Without a home directory or a configured location, these sources have no default roots. A non-empty `ZCODE_HOME` containing only invalid roots does not fall back to `~/.zcode`.

## CLAUDE_CONFIG_DIR

Specifies where ccusage should look for Claude Code data. See [Claude Code](/guide/claude/) for default paths, multiple-directory behavior, and Claude-specific examples.

## CCUSAGE_CLAUDE_DAILY_CACHE

On Unix, set this variable to `1` to speed up repeated [daily reports](/guide/daily-reports) over Claude Code transcripts. It is off by default.

```sh
CCUSAGE_CLAUDE_DAILY_CACHE=1 ccusage claude daily --offline
```

The first run reads the full history. For up to five minutes, later runs can reuse totals for completed days. They still check the files and read recent activity. Changes to the ccusage executable, an archived file, model aliases, pricing settings, the report day or time zone rules force a fresh calculation. So do possible duplicates between old and new records.

This applies to Claude Code in both `ccusage daily` and `ccusage claude daily`, including the daily totals used by weekly and monthly reports. If OpenCode needs Claude session IDs to exclude mirrored usage, ccusage reads the transcripts again. Use offline pricing or `--mode display`. A date range, a project filter, `--instances` or `--debug` bypasses reuse.

The private file `ccusage-semaphore/claude-days.bin` in the system temporary directory can contain dates, model names, token counts, costs and salted digests of file and record identifiers. It contains no prompts or raw paths. The file is at most 8 MiB. Hits do not extend its lifetime. Expired data can remain on disk until replaced or removed. Leave the variable unset on filesystems where a write can go unnoticed by file metadata checks.

If another user owns `ccusage-semaphore` or other users can write to it, look for `claude-days.bin` under `ccusage-semaphore-<uid>` instead. The fallback directory must belong to you and allow no group or other access. If it has broader permissions, ccusage skips caching. Check ownership before restoring mode `0700` on your own directory.

## CCUSAGE_INDEX_DIR

On Unix, set this variable to an existing, private directory to speed up repeated [Codex reports](/guide/codex/) over compressed `.jsonl.zst` files. The index is off by default. Use an absolute path without symbolic links or `..` components. You must own the directory and only your account may write to it.

```sh
mkdir -m 700 "$HOME/.ccusage-index"
CCUSAGE_INDEX_DIR="$HOME/.ccusage-index" ccusage codex daily --offline
```

The first report builds the index and can take longer. Each subsequent report reads the compressed bytes again to check for changes. When both the file identity and the content match, ccusage reuses parsed usage records and recalculates pricing and session ownership. Plain JSONL files and statusline requests bypass the index. Unsupported platforms, unavailable directories and unusable entries fall back to normal processing.

The `ccusage-file-cache-v1` subdirectory contains unencrypted usage data, including token counts, models, timestamps, session and response identifiers, and relationships between sessions. It excludes conversation text. Keep the directory private. Each source can be up to 1 GiB and each stored payload up to 8 MiB. There is no total size limit or automatic expiry. Removing a log removes it from future reports, but its index entry can remain on disk. To clear the index, delete this subdirectory while ccusage is idle.

## Telemetry

`CCUSAGE_TELEMETRY_DISABLED`, `DO_NOT_TRACK`, and `CI` disable the anonymous daily usage ping when their value is non-empty and is neither `0` nor `false`. The comparison ignores surrounding whitespace, and `false` is case-insensitive. `CCUSAGE_TELEMETRY_DEBUG=1` prints the payload instead of sending it. See [Telemetry](/guide/telemetry) for exactly what is sent.

## LOG_LEVEL

Controls warnings, progress, and pricing logs. `LOG_LEVEL=0` also hides table titles; table rows and JSON data are unchanged. `--debug` still prints skipped-input details.

| Value          | Effect                                                         |
| -------------- | -------------------------------------------------------------- |
| `0`            | Silence aggregated warnings, progress output, and table titles |
| `4` or higher  | Also log pricing refresh details                               |
| unset or other | Default: warnings and progress output                          |

### Usage Examples

```bash
# Get clean JSON output without logs
LOG_LEVEL=0 ccusage daily --json | jq '.totals.totalCost'

# Silent logs when piping to other commands
LOG_LEVEL=0 ccusage monthly --json | python analyze.py

# See pricing refresh details while troubleshooting
LOG_LEVEL=4 ccusage daily --debug
```

## SSL_CERT_FILE

Online pricing fetches trust the operating system's certificate store by default, so a TLS-inspecting proxy whose CA is installed there (Zscaler, Cloudflare WARP, Netskope) needs no extra setup. When the system has no CA certificates, as in some minimal Linux containers, ccusage trusts its embedded Mozilla roots instead. Set `SSL_CERT_FILE` to a PEM bundle to trust only the certificates in that file, for example a bundle that contains your proxy's CA:

```bash
SSL_CERT_FILE=/path/to/corporate-ca-bundle.pem ccusage daily
```

If the file is missing or contains no usable certificates, the online refresh fails and ccusage uses its [embedded pricing](/guide/cost-modes#missing-prices). A missing-price warning names the failure, and `LOG_LEVEL=4` logs it. Only pricing fetches read `SSL_CERT_FILE`; an empty value fails the online refresh, so unset the variable to use the default trust policy.

The pricing client connects only with TLS 1.3 and X25519 key exchange, and accepts only RSA or ECDSA handshake signatures (Ed25519 is not accepted). Certificate chains verified with rustls-webpki—on Linux, in the embedded-roots fallback, and whenever `SSL_CERT_FILE` supplies the roots—must also use RSA or ECDSA signatures; macOS and Windows verify chains with the OS verifier when they use the OS trust store. A trusted CA is not enough for a TLS-inspecting proxy that offers only TLS 1.2 or other key-exchange groups: pricing fetches through it still fail.

## Additional Environment Variables

### NO_COLOR

Disable colored output (standard CLI convention):

```bash
export NO_COLOR=1
ccusage daily  # No color formatting
```

### FORCE_COLOR

Force colored output even when piping:

```bash
export FORCE_COLOR=1
ccusage daily | less -R  # Preserves colors
```

## Setting Environment Variables

### Temporary (Current Session)

```bash
# Set for single command
LOG_LEVEL=0 ccusage daily

# Set for current shell session
export CODEX_HOME="/path/to/codex,/archive/codex"
ccusage daily
```

### Permanent (Shell Profile)

Add to your shell configuration file:

#### Bash (~/.bashrc)

```bash
export CODEX_HOME="$HOME/.codex"
```

#### Zsh (~/.zshrc)

```zsh
export CODEX_HOME="$HOME/.codex"
```

#### Fish (~/.config/fish/config.fish)

```fish
set -x CODEX_HOME "$HOME/.codex"
```

#### PowerShell (Profile.ps1)

```powershell
$env:CODEX_HOME = "$env:USERPROFILE\.codex"
```

## Precedence

The data directory variables replace a source's default locations, except `ORCA_USER_DATA_PATH` and `T3CODE_HOME`, which add to them; they do not interact with report options. Report options come only from command-line arguments, then the [configuration file](/guide/config-files#configuration-priority), then built-in defaults. Some sources also accept a path option, such as `--pi-path` or `pi.defaults.piPath`, which takes precedence over the source's environment variable.

## Debugging

To see which environment variables are set:

```bash
env | grep -E "CLAUDE|CODEX|OPENCODE|AMP|DROID|CODEBUFF|CLINE|HERMES|PI_AGENT|GOOSE|OPENCLAW|KILO|KIMI|QWEN|COPILOT|GEMINI|ANTIGRAVITY|ORCA_USER_DATA_PATH|T3CODE_HOME|GROK|ZCODE|DSH|CCUSAGE_CLAUDE_DAILY_CACHE|CCUSAGE_INDEX_DIR|LOG_LEVEL"
```

## Related Documentation

- [Command-Line Options](/guide/cli-options) - CLI arguments and flags
- [Configuration Files](/guide/config-files) - JSON configuration files
- [Configuration Overview](/guide/configuration) - Complete configuration guide
