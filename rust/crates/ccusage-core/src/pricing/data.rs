use super::{
    CacheDefaults, DEFAULT_LONG_CONTEXT_THRESHOLD_TOKENS, LongContext, LongContextMode,
    LongContextRates, PricingSchedule, ScheduledRates, Successor,
};

// NOTE(2026-11-20): OpenAI charges no cache-write surcharge through GPT-5.5 and reads cached input at 0.1× on current models at https://developers.openai.com/api/docs/guides/prompt-caching. Use these multipliers when a row omits cache rates.
pub(super) const WRITES_AT_INPUT_RATE: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.1,
};

// NOTE(2026-11-20): Anthropic lists 1.25× for five-minute writes, 2× for one-hour writes and 0.1× reads for models without a lower read rate at https://platform.claude.com/docs/en/about-claude/pricing. Use these multipliers when a row omits cache rates.
pub(super) const WRITES_SURCHARGED: CacheDefaults = CacheDefaults {
    write_x: 1.25,
    write_1h_x: 2.0,
    read_x: 0.1,
};

// NOTE(2026-11-20): Anthropic reads cache at 0.05× on Opus 5.5 and Sonnet 5.5 at https://platform.claude.com/docs/en/about-claude/pricing. Use these multipliers when a row omits cache rates.
const ANTHROPIC_5_5: CacheDefaults = CacheDefaults {
    read_x: 0.05,
    ..WRITES_SURCHARGED
};

// NOTE(2026-11-20): Anthropic reads cache at 0.025× on Fable and Mythos 5.1 and 5.2 at https://platform.claude.com/docs/en/about-claude/pricing. Use these multipliers when a row omits cache rates.
const ANTHROPIC_FABLE_MYTHOS_5: CacheDefaults = CacheDefaults {
    read_x: 0.025,
    ..WRITES_SURCHARGED
};

// NOTE(2026-11-20): OpenAI charges 1.25× for 30-minute writes and 2.5× for 12-hour writes from GPT-5.6, with 0.1× reads at https://developers.openai.com/api/docs/guides/prompt-caching. Use these multipliers when a row omits cache rates.
const OPENAI_GPT_5_6: CacheDefaults = CacheDefaults {
    write_x: 1.25,
    write_1h_x: 2.5,
    read_x: 0.1,
};

// NOTE(2026-11-20): OpenAI reads cache at 0.05× on GPT-6.2 Astra, GPT-6.2 Sol, GPT-6.1 Sol and GPT-6.1 Terra at https://developers.openai.com/api/docs/guides/prompt-caching. Use these multipliers when a row omits cache rates.
pub(super) const OPENAI_GPT_6_REDUCED_READ: CacheDefaults = CacheDefaults {
    read_x: 0.05,
    ..OPENAI_GPT_5_6
};

// NOTE(2026-11-20): Gemini 2.5 and 3.x read cache at 0.1× and implicit caching has no write charge; explicit caching adds an hourly storage fee instead at https://ai.google.dev/gemini-api/docs/pricing. Use these multipliers when a row omits cache rates.
const GEMINI: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.1,
};

// NOTE(2026-11-20): Gemini 4 models read cache at 0.05× (e.g. $2.00 input, $0.10 cached) at https://ai.google.dev/gemini-api/docs/pricing. Use these multipliers when a row omits cache rates.
const GEMINI_4: CacheDefaults = CacheDefaults {
    read_x: 0.05,
    ..GEMINI
};

// NOTE(2026-11-20): DeepSeek lists cache hits and misses only, so writes cost the miss rate; V4 Flash hits are $0.006 against $0.30 (0.02×) and V4 Pro 0.033×, so 0.02× is an estimate from the default model at https://api-docs.deepseek.com/quick_start/pricing. Use these multipliers when a row omits cache rates.
const DEEPSEEK: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.02,
};

// NOTE(2026-11-20): xAI lists no cache-write charge and Grok 4.6 and 4.7 read cache at 0.25× ($2.00 input, $0.50 cached) at https://docs.x.ai/developers/pricing. Use these multipliers when a row omits cache rates.
const XAI: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.25,
};

// NOTE(2026-11-20): xAI reads Grok 4.5 cache at 0.15× at https://docs.x.ai/developers/pricing. Use these multipliers when a row omits cache rates.
const XAI_GROK_4_5: CacheDefaults = CacheDefaults {
    read_x: 0.15,
    ..XAI
};

// NOTE(2026-11-20): Moonshot lists Kimi K3 five-minute writes at the input rate, one-hour writes at 2× and cached input at 0.1× at https://platform.moonshot.ai/docs/pricing/chat. Use these multipliers when a row omits cache rates.
const MOONSHOT_KIMI_K3: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 2.0,
    read_x: 0.1,
};

// NOTE(2026-11-20): Z.ai lists no cache-write fee and GLM-5, GLM-5.3 and GLM-5.3-Flash cached input at 0.19–0.2× at https://docs.z.ai/guides/overview/pricing. Use these multipliers when a row omits cache rates.
const ZAI_GLM: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.2,
};

// NOTE(2026-11-20): Alibaba Model Studio bills implicit cache creation at 100% and hits at 20% of input; explicit caching (125% / 10%) needs request markers at https://www.alibabacloud.com/help/en/model-studio/context-cache. Use these multipliers when a row omits cache rates.
const QWEN: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.2,
};

// NOTE(2026-11-20): MiniMax bills new input at the standard rate, and M3 reads cache at 0.2× ($0.60 input, $0.12 cached) at https://platform.minimax.io/docs/guides/pricing. Use these multipliers when a row omits cache rates.
const MINIMAX: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.2,
};

// NOTE(2026-11-20): Mistral's own models read cache at 0.1× (e.g. Large 4 $0.7 input, $0.07 cached); it lists no write price, so writes at the input rate are an estimate at https://mistral.ai/pricing/api. Use these multipliers when a row omits cache rates.
const MISTRAL: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.1,
};

// NOTE(2026-11-20): Bedrock reads Amazon Nova cache at 75% below input and lists no Nova cache-write price at https://aws.amazon.com/bedrock/pricing/. Use these multipliers when a row omits cache rates.
const AMAZON_NOVA: CacheDefaults = CacheDefaults {
    write_x: 1.0,
    write_1h_x: 1.0,
    read_x: 0.25,
};

pub(super) static CACHE_DEFAULTS_BY_SEGMENT_PREFIX: &[(&str, &CacheDefaults)] = &[
    ("claude-fable-5-1", &ANTHROPIC_FABLE_MYTHOS_5),
    ("claude-fable-5-2", &ANTHROPIC_FABLE_MYTHOS_5),
    ("claude-mythos-5-1", &ANTHROPIC_FABLE_MYTHOS_5),
    ("claude-mythos-5-2", &ANTHROPIC_FABLE_MYTHOS_5),
    ("claude-opus-5-5", &ANTHROPIC_5_5),
    ("claude-sonnet-5-5", &ANTHROPIC_5_5),
    ("claude-", &WRITES_SURCHARGED),
    ("gpt-6-2-astra", &OPENAI_GPT_6_REDUCED_READ),
    ("gpt-6-2-sol", &OPENAI_GPT_6_REDUCED_READ),
    ("gpt-6-1-sol", &OPENAI_GPT_6_REDUCED_READ),
    ("gpt-6-1-terra", &OPENAI_GPT_6_REDUCED_READ),
    ("openai-gpt-6-2-astra", &OPENAI_GPT_6_REDUCED_READ),
    ("openai-gpt-6-2-sol", &OPENAI_GPT_6_REDUCED_READ),
    ("openai-gpt-6-1-sol", &OPENAI_GPT_6_REDUCED_READ),
    ("openai-gpt-6-1-terra", &OPENAI_GPT_6_REDUCED_READ),
    ("gpt-5-6", &OPENAI_GPT_5_6),
    ("gpt-5-7", &OPENAI_GPT_5_6),
    ("gpt-5-8", &OPENAI_GPT_5_6),
    ("gpt-5-9", &OPENAI_GPT_5_6),
    ("gpt-6", &OPENAI_GPT_5_6),
    ("openai-gpt-5-6", &OPENAI_GPT_5_6),
    ("openai-gpt-5-7", &OPENAI_GPT_5_6),
    ("openai-gpt-5-8", &OPENAI_GPT_5_6),
    ("openai-gpt-5-9", &OPENAI_GPT_5_6),
    ("openai-gpt-6", &OPENAI_GPT_5_6),
    ("codex-", &WRITES_AT_INPUT_RATE),
    ("gpt-", &WRITES_AT_INPUT_RATE),
    ("chatgpt-", &WRITES_AT_INPUT_RATE),
    ("o1-", &WRITES_AT_INPUT_RATE),
    ("o3-", &WRITES_AT_INPUT_RATE),
    ("o4-", &WRITES_AT_INPUT_RATE),
    ("openai-codex-", &WRITES_AT_INPUT_RATE),
    ("openai-gpt-", &WRITES_AT_INPUT_RATE),
    ("openai-chatgpt-", &WRITES_AT_INPUT_RATE),
    ("openai-o1-", &WRITES_AT_INPUT_RATE),
    ("openai-o3-", &WRITES_AT_INPUT_RATE),
    ("openai-o4-", &WRITES_AT_INPUT_RATE),
    ("gemini-4", &GEMINI_4),
    ("gemini-", &GEMINI),
    ("deepseek-", &DEEPSEEK),
    ("grok-4-5", &XAI_GROK_4_5),
    ("grok-", &XAI),
    ("kimi-k3", &MOONSHOT_KIMI_K3),
    ("glm-", &ZAI_GLM),
    ("qwen", &QWEN),
    ("minimax-m", &MINIMAX),
    ("mistral-", &MISTRAL),
    ("devstral-", &MISTRAL),
    ("codestral-", &MISTRAL),
    ("ministral-", &MISTRAL),
    ("magistral-", &MISTRAL),
    ("pixtral-", &MISTRAL),
    ("nova-", &AMAZON_NOVA),
];

pub(super) static CACHE_DEFAULTS_BY_SEGMENT: &[(&str, &CacheDefaults)] = &[
    ("o1", &WRITES_AT_INPUT_RATE),
    ("o3", &WRITES_AT_INPUT_RATE),
    ("o4", &WRITES_AT_INPUT_RATE),
    ("openai-o1", &WRITES_AT_INPUT_RATE),
    ("openai-o3", &WRITES_AT_INPUT_RATE),
    ("openai-o4", &WRITES_AT_INPUT_RATE),
];

pub(super) static CACHE_DEFAULTS_BY_PROVIDER: &[(&str, &CacheDefaults)] = &[
    ("openai", &WRITES_AT_INPUT_RATE),
    ("text-completion-openai", &WRITES_AT_INPUT_RATE),
    ("azure", &WRITES_AT_INPUT_RATE),
    ("azure_text", &WRITES_AT_INPUT_RATE),
    ("anthropic", &WRITES_SURCHARGED),
    ("bedrock", &WRITES_SURCHARGED),
    ("bedrock_converse", &WRITES_SURCHARGED),
    ("vertex_ai-anthropic_models", &WRITES_SURCHARGED),
];

// NOTE(2026-11-19, #2236): A reasoning-effort level selects how a listed model runs, `latest` or `default` selects which snapshot of it answers, and OpenRouter's `:beta` variant routes to the same listing; all bill at that model's rates. Any other word after a listed id names a different model, so a fuzzy match must not borrow the listed id's row for it.
pub(super) static PRICE_NEUTRAL_SUFFIX_WORDS: &[&str] = &[
    "minimal",
    "low",
    "medium",
    "high",
    "xhigh",
    "extra-low",
    "extra-high",
    "latest",
    "default",
    "beta",
];

// NOTE(2026-11-20): These vendors bill a thinking or reasoning run as ordinary output tokens at the model's own rates, so the variant word names the same model only for that vendor's ids. Alibaba prices some Qwen models' thinking output separately (https://www.alibabacloud.com/help/en/model-studio/model-pricing), so the word stays a model word for every other family.
pub(super) static FAMILY_PRICE_NEUTRAL_SUFFIX_WORDS: &[(&str, &[&str])] = &[
    // NOTE(2026-11-20): Anthropic bills thinking as output tokens at https://platform.claude.com/docs/en/build-with-claude/thinking-steering-and-cost. A thinking id bills at its model's rates.
    ("claude-", &["thinking"]),
    // NOTE(2026-11-20): Google lists one output price including thinking tokens per Gemini model at https://ai.google.dev/gemini-api/docs/pricing. A thinking id bills at its model's rates.
    ("gemini-", &["thinking"]),
    // NOTE(2026-11-20): DeepSeek lists one price for both thinking and non-thinking modes at https://api-docs.deepseek.com/quick_start/pricing. A thinking id bills at its model's rates.
    ("deepseek-", &["thinking"]),
    // NOTE(2026-11-20): Z.ai turns thinking on per request at https://docs.z.ai/guides/capabilities/thinking-mode and lists one output price per GLM model at https://docs.z.ai/guides/overview/pricing. A thinking id bills at its model's rates.
    ("glm-", &["thinking"]),
    // NOTE(2026-11-20): xAI lists reasoning and non-reasoning ids at identical rates at https://docs.x.ai/developers/pricing. Either id bills at its model's rates.
    ("grok-", &["non-reasoning", "reasoning"]),
    // NOTE(2026-11-20): Moonshot states that `reasoning_content` counts towards the input/output token quota at https://platform.kimi.ai/docs/guide/use-thinking-models.md and lists one output price per Kimi model at https://platform.kimi.ai/docs/pricing/chat. A thinking id bills at its model's rates.
    ("kimi-", &["thinking"]),
    // NOTE(2026-11-20): Mistral defines `reasoning_tokens` as output tokens at https://docs.mistral.ai/studio/agents/reference/turn-records.md, says reasoning only raises output token usage at https://docs.mistral.ai/inference/conversations/reasoning and lists one output price per model at https://docs.mistral.ai/inference/pricing. A thinking id bills at its model's rates.
    ("mistral-", &["thinking"]),
    // NOTE(2026-11-20): Alibaba lists these Qwen models under "Non-thinking and thinking modes" with one output price, or with equal non-thinking and thinking output prices, at https://www.alibabacloud.com/help/en/model-studio/model-pricing (qwen3-max at https://web.archive.org/web/20260802131610/https://www.alibabacloud.com/help/en/model-studio/model-pricing). A thinking id bills at its model's rates. qwen-plus, qwen-turbo and the open qwen3-8b/14b/30b-a3b/235b-a22b models charge more for thinking output, so they are absent here.
    ("qwen4-max", &["thinking"]),
    ("qwen3.8-max", &["thinking"]),
    ("qwen3.7-max", &["thinking"]),
    ("qwen3.6-max", &["thinking"]),
    ("qwen3-max", &["thinking"]),
    ("qwen3.7-plus", &["thinking"]),
    ("qwen3.6-plus", &["thinking"]),
    ("qwen3.5-plus", &["thinking"]),
    ("qwen3.8-flash", &["thinking"]),
    ("qwen3.7-flash", &["thinking"]),
    ("qwen3.6-flash", &["thinking"]),
    ("qwen3.5-flash", &["thinking"]),
    ("qwen-flash", &["thinking"]),
    ("qwen3-vl-plus", &["thinking"]),
    ("qwen3-vl-flash", &["thinking"]),
    ("qwen3.8-27b", &["thinking"]),
    ("qwen3.6-35b-a3b", &["thinking"]),
    ("qwen3.6-27b", &["thinking"]),
    ("qwen3.5-397b-a17b", &["thinking"]),
    ("qwen3.5-122b-a10b", &["thinking"]),
    ("qwen3.5-35b-a3b", &["thinking"]),
    ("qwen3.5-27b", &["thinking"]),
    ("qwen3-32b", &["thinking"]),
];

pub(super) struct HostListing {
    pub(super) spellings: &'static [&'static str],
    pub(super) prefixes: &'static [&'static str],
    pub(super) bare_providers: &'static [&'static str],
    pub(super) model_id_words: &'static [&'static str],
}

pub(super) const BEDROCK_HOST: u8 = 0;

// NOTE(2026-11-21, #2229): Agents log a cloud host under models.dev's IDs (`amazon-bedrock` at https://models.dev/providers/amazon-bedrock, `azure`, `google-vertex`) while LiteLLM keys the same listings `bedrock/…`, `azure/…` and `vertex_ai/…`, and keeps Bedrock's default-region rows bare under `bedrock_converse` (https://docs.litellm.ai/docs/providers/bedrock). Each entry lists the logged spellings of one host and where LiteLLM keeps its listing, so every adapter reaches the same host row.
pub(super) static HOSTS: &[HostListing] = &[
    HostListing {
        spellings: &[
            "bedrock",
            "amazon_bedrock",
            "aws_bedrock",
            "bedrock_converse",
        ],
        prefixes: &["bedrock", "bedrock_converse"],
        bare_providers: &["bedrock_converse", "bedrock"],
        // NOTE(2026-11-21, #2229): Bedrock model IDs start with the model provider or a cross-region inference geography followed by `.`, as in `moonshotai.kimi-k2-thinking` or `us.anthropic.…` (https://docs.aws.amazon.com/bedrock/latest/userguide/models-supported.html, https://docs.aws.amazon.com/bedrock/latest/userguide/inference-profiles-support.html). A model with this spelling can use Bedrock pricing when the logged provider does not establish a direct route.
        model_id_words: &[
            "ai21",
            "amazon",
            "anthropic",
            "apac",
            "au",
            "ca",
            "cohere",
            "deepseek",
            "eu",
            "global",
            "google",
            "in",
            "jp",
            "meta",
            "minimax",
            "mistral",
            "moonshot",
            "moonshotai",
            "nvidia",
            "openai",
            "qwen",
            "stability",
            "twelvelabs",
            "us",
            "us-gov",
            "writer",
            "xai",
            "zai",
        ],
    },
    HostListing {
        spellings: &["azure", "azure_openai"],
        prefixes: &["azure"],
        bare_providers: &[],
        model_id_words: &[],
    },
    HostListing {
        spellings: &["vertex_ai", "google_vertex"],
        prefixes: &["vertex_ai"],
        bare_providers: &[],
        model_id_words: &[],
    },
];

// NOTE(2026-11-21, #2226): Google publishes its Gemini Developer API models as `google/<id>` on models.dev and to agents, while LiteLLM keys the same rows `gemini/<id>`. Both name Google's own listing, so `google/` reads as the vendor row rather than a reseller.
pub(super) static VENDOR_SPELLINGS: &[(&str, &str)] = &[("google", "gemini")];

// NOTE(2026-11-21, #2227): xAI lists separate "(≥ 200k prompt tokens)" rows and bills every token of such a request at them at https://docs.x.ai/developers/pricing. LiteLLM's above-200k fields on xAI's own rows describe that tier, not a marginal one. A request is long when its context exceeds the threshold, so 199,999 makes a 200,000-token prompt long.
pub(super) const XAI_LONG_CONTEXT_THRESHOLD: u64 = 199_999;

pub(super) struct WholeRequestVendor {
    pub(super) model_families: &'static [&'static str],
    pub(super) namespaces: &'static [&'static str],
    pub(super) threshold: u64,
}

// NOTE(2026-11-21, #2472): Google prices Gemini prompts over 200K as whole requests (https://ai.google.dev/gemini-api/docs/pricing). The cutoff here applies to LiteLLM split fields. Models.dev supplies a cutoff per model.
// NOTE(2026-11-22, #2495): Bedrock's geographic and global Claude Sonnet 4.5 listings can have different rates (https://aws.amazon.com/blogs/machine-learning/unlock-global-ai-inference-scalability-using-new-global-cross-region-inference-on-amazon-bedrock-with-anthropics-claude-sonnet-4-5/). Match the model family so each listing applies its own tier to the whole request.
pub(super) static WHOLE_REQUEST_LONG_CONTEXT_VENDORS: &[WholeRequestVendor] = &[
    WholeRequestVendor {
        model_families: &[
            "claude",
            "anthropic-claude",
            "anthropic--claude",
            "databricks-claude",
        ],
        namespaces: &["anthropic"],
        threshold: DEFAULT_LONG_CONTEXT_THRESHOLD_TOKENS,
    },
    WholeRequestVendor {
        model_families: &["gemini", "google-gemini", "databricks-gemini"],
        namespaces: &["gemini", "google"],
        threshold: DEFAULT_LONG_CONTEXT_THRESHOLD_TOKENS,
    },
    WholeRequestVendor {
        model_families: &[
            "grok",
            "grok4",
            "xai-grok",
            "x-ai-grok",
            "spacexai-grok",
            "databricks-grok",
        ],
        namespaces: &["xai"],
        threshold: XAI_LONG_CONTEXT_THRESHOLD,
    },
];

pub(super) struct CuratedLongContext {
    pub(super) input: f64,
    pub(super) output: f64,
    pub(super) long_context: Option<LongContext>,
    pub(super) schedule: Option<&'static str>,
}

const fn whole_request(threshold: u64, tier: [f64; 5]) -> LongContext {
    let [input, output, cache_create, cache_create_1h, cache_read] = tier;
    LongContext {
        threshold,
        mode: LongContextMode::WholeRequest,
        rates: LongContextRates {
            input: Some(input),
            output: Some(output),
            cache_create: Some(cache_create),
            cache_create_1h: Some(cache_create_1h),
            cache_read: Some(cache_read),
        },
    }
}

const fn whole_request_tier(
    input: f64,
    output: f64,
    threshold: u64,
    tier: [f64; 5],
) -> CuratedLongContext {
    CuratedLongContext {
        input,
        output,
        long_context: Some(whole_request(threshold, tier)),
        schedule: None,
    }
}

const fn standard_rates_only(input: f64, output: f64) -> CuratedLongContext {
    CuratedLongContext {
        input,
        output,
        long_context: None,
        schedule: None,
    }
}

const ANTHROPIC_1M_GA_MS: i64 = 1_773_360_000_000;

const fn premium_until_1m_ga(input: f64, output: f64, tier: [f64; 5]) -> PricingSchedule {
    let standard = ScheduledRates {
        input,
        output,
        cache_create: input * 1.25,
        cache_read: input * 0.1,
        long_context: None,
    };
    PricingSchedule {
        cutoff_ms: ANTHROPIC_1M_GA_MS,
        peak_weekdays: 1..=5,
        peak_hours: &[],
        before: ScheduledRates {
            long_context: Some(whole_request(200_000, tier)),
            ..standard
        },
        off_peak: standard,
        peak: standard,
        successor: None,
        follows_row: true,
        flat_in_fast_mode: true,
        vendor: "anthropic",
    }
}

// NOTE(2026-11-21, #2235): Anthropic billed every token of a Sonnet 4 or Sonnet 4.5 request above 200K input tokens (cache reads and writes included) at $6 input and $22.50 output per 1M, with the prompt caching multipliers on top, at https://web.archive.org/web/20260201050917/https://platform.claude.com/docs/en/about-claude/pricing. https://claude.com/blog/1m-context lists the same $6 / $22.50 for Sonnet 4 prompts over 200K, and https://platform.claude.com/docs/en/release-notes/overview (February 2026) says long context pricing applies to Sonnet 4.5 and Sonnet 4 requests exceeding 200k input tokens. The current page no longer lists that tier because both models are back to a 200K window, so the rates still apply to the requests sent while the 1M beta ran. Every row at a model's list rates takes its tier, whichever catalogue it comes from; a host that bills its own rates keeps its own.
const ANTHROPIC_SONNET_4_LONG_CONTEXT: CuratedLongContext =
    whole_request_tier(3e-6, 15e-6, 200_000, [6e-6, 22.5e-6, 7.5e-6, 12e-6, 0.6e-6]);

// NOTE(2026-11-21, #2235): Anthropic bills a whole Haiku 5.5 request whose prompt is over 100,000 tokens at $0.50 input, $0.625 five-minute writes, $1 one-hour writes, $0.05 cache hits and $2.50 output per 1M at https://platform.claude.com/docs/en/about-claude/pricing. Claude 4.6 and later models other than Haiku 5.5 bill their full 1M window at standard rates on the same page.
const ANTHROPIC_HAIKU_5_5_LONG_CONTEXT: CuratedLongContext = whole_request_tier(
    0.1e-6,
    0.5e-6,
    100_000,
    [0.5e-6, 2.5e-6, 0.625e-6, 1e-6, 0.05e-6],
);

// NOTE(2026-11-21, #2451): Anthropic bills the full 1M window of Claude 4.6 and later models, other than Haiku 5.5, at standard rates ("A 900k-token request is billed at the same per-token rate as a 9k-token request") at https://platform.claude.com/docs/en/about-claude/pricing. models.dev still lists a 200K tier for some Sonnet 4.6, Opus 4.6 and Opus 4.7 spellings, so rows at these list rates drop it. Opus 4.7 and 4.8 launched after the change and never had a premium.
// NOTE(2026-11-21, #2451): Until the 1M window left beta "at standard pricing" on March 13, 2026 (https://platform.claude.com/docs/en/release-notes/overview), Opus 4.6 and Sonnet 4.6 requests exceeding 200K input tokens paid the long context pricing that the February 2026 entry on the same page names: $10 / $37.50 for Opus 4.6 and $6 / $22.50 for Sonnet 4.6 per 1M, every token of the request, caching multipliers on top, at https://web.archive.org/web/20260301150515/https://platform.claude.com/docs/en/about-claude/pricing. The release note gives no hour, so the premium ends at 00:00 UTC that day. Fast mode never paid it: the same capture says "Fast mode includes the full 1M context window at no additional long context charge", and https://platform.claude.com/docs/en/about-claude/pricing says "Fast mode pricing applies across the full context window, including requests over 200k input tokens", so a fast request bills its flat fast rate at every context size.
const SONNET_4_6_1M_BETA: PricingSchedule =
    premium_until_1m_ga(3e-6, 15e-6, [6e-6, 22.5e-6, 7.5e-6, 12e-6, 0.6e-6]);
const OPUS_4_6_1M_BETA: PricingSchedule =
    premium_until_1m_ga(5e-6, 25e-6, [10e-6, 37.5e-6, 12.5e-6, 20e-6, 1e-6]);
const ANTHROPIC_SONNET_4_6: CuratedLongContext = CuratedLongContext {
    schedule: Some("claude-sonnet-4-6"),
    ..standard_rates_only(3e-6, 15e-6)
};
const ANTHROPIC_OPUS_4_6: CuratedLongContext = CuratedLongContext {
    schedule: Some("claude-opus-4-6"),
    ..standard_rates_only(5e-6, 25e-6)
};
const ANTHROPIC_OPUS_4_7: CuratedLongContext = standard_rates_only(5e-6, 25e-6);

pub(super) static ANTHROPIC_LONG_CONTEXT: &[(&str, CuratedLongContext)] = &[
    ("claude-sonnet-4", ANTHROPIC_SONNET_4_LONG_CONTEXT),
    ("claude-sonnet-4-5", ANTHROPIC_SONNET_4_LONG_CONTEXT),
    ("claude-haiku-5-5", ANTHROPIC_HAIKU_5_5_LONG_CONTEXT),
    ("claude-sonnet-4-6", ANTHROPIC_SONNET_4_6),
    ("claude-4-6-sonnet", ANTHROPIC_SONNET_4_6),
    ("claude-opus-4-6", ANTHROPIC_OPUS_4_6),
    ("claude-opus-4-7", ANTHROPIC_OPUS_4_7),
    ("claude-opus-4-8", ANTHROPIC_OPUS_4_7),
];

pub(super) static ALIASES: &[(&str, &str)] = &[
    ("gpt-reserve", "gpt-5.6-luna"),
    ("gpt-5.6", "gpt-5.6-sol"),
    ("gpt-5.3-spark", "gpt-5.3-codex-spark"),
];

// NOTE(2026-08-31, #1679): DeepSeek V4 changed rates on August 16, 2026. Preserve the earlier rates for earlier usage (rates recorded in #1643).
// NOTE(2026-11-17): DeepSeek lists weekday peak windows of 01:00–04:00 and 06:00–10:00 UTC at https://api-docs.deepseek.com/quick_start/pricing/. Use UTC so report timezone cannot change the rate.
// NOTE(2026-11-20, #2401): DeepSeek's new pricing took effect at 04:00 UTC on September 10, 2026, and the retired V4 Flash ids are billed at the Flash rates from that instant: https://api-docs.deepseek.com/news/news260910/. Legacy ids hand off to the `deepseek-flash` rates from then on.
const DEEPSEEK_V4_1_FLASH_MS: i64 = 1_789_012_800_000;
const DEEPSEEK_V4_FLASH: PricingSchedule = PricingSchedule {
    cutoff_ms: 1_786_896_000_000,
    peak_weekdays: 1..=5,
    peak_hours: &[1..4, 6..10],
    before: ScheduledRates {
        input: 0.14e-6,
        output: 0.28e-6,
        cache_create: 0.14e-6,
        cache_read: 0.0028e-6,
        long_context: None,
    },
    off_peak: ScheduledRates {
        input: 0.22e-6,
        output: 0.66e-6,
        cache_create: 0.22e-6,
        cache_read: 0.007e-6,
        long_context: None,
    },
    peak: ScheduledRates {
        input: 0.44e-6,
        output: 1.32e-6,
        cache_create: 0.44e-6,
        cache_read: 0.014e-6,
        long_context: None,
    },
    // NOTE(2026-11-20, #2401): DeepSeek retired V4 Flash but still accepts `deepseek-v4-flash` and `deepseek-v4-flash-vision-exp` at https://api-docs.deepseek.com/quick_start/pricing/. Both ids follow this handoff instead of the V4 Flash rates above.
    successor: Some(Successor {
        from_ms: DEEPSEEK_V4_1_FLASH_MS,
        schedule: &DEEPSEEK_FLASH,
    }),
    follows_row: false,
    flat_in_fast_mode: false,
    vendor: "deepseek",
};
// NOTE(2026-11-21, #2167): The September 14 switch to V4.1 Flash rates announced at https://api-docs.deepseek.com/news/news260910/ is outdated, as https://api-docs.deepseek.com/updates/ confirms V4 Pro billing stayed unchanged. A Flash successor would misprice Pro requests.
const DEEPSEEK_V4_PRO: PricingSchedule = PricingSchedule {
    cutoff_ms: 1_786_896_000_000,
    peak_weekdays: 1..=5,
    peak_hours: &[1..4, 6..10],
    before: ScheduledRates {
        input: 0.435e-6,
        output: 0.87e-6,
        cache_create: 0.435e-6,
        cache_read: 0.003625e-6,
        long_context: None,
    },
    off_peak: ScheduledRates {
        input: 0.66e-6,
        output: 1.98e-6,
        cache_create: 0.66e-6,
        cache_read: 0.022e-6,
        long_context: None,
    },
    peak: ScheduledRates {
        input: 1.32e-6,
        output: 3.96e-6,
        cache_create: 1.32e-6,
        cache_read: 0.044e-6,
        long_context: None,
    },
    successor: None,
    follows_row: false,
    flat_in_fast_mode: false,
    vendor: "deepseek",
};

// NOTE(2026-11-21, #2167): DeepSeek lists the V4.1 Flash rates at https://api-docs.deepseek.com/quick_start/pricing/. Apply them from the 04:00 UTC cutoff on September 10, 2026 announced at https://api-docs.deepseek.com/news/news260910/.
const DEEPSEEK_FLASH: PricingSchedule = PricingSchedule {
    cutoff_ms: DEEPSEEK_V4_1_FLASH_MS,
    peak_weekdays: 1..=5,
    peak_hours: &[1..4, 6..10],
    before: ScheduledRates {
        input: 0.3e-6,
        output: 1.2e-6,
        cache_create: 0.3e-6,
        cache_read: 0.006e-6,
        long_context: None,
    },
    off_peak: ScheduledRates {
        input: 0.15e-6,
        output: 0.6e-6,
        cache_create: 0.15e-6,
        cache_read: 0.003e-6,
        long_context: None,
    },
    peak: ScheduledRates {
        input: 0.3e-6,
        output: 1.2e-6,
        cache_create: 0.3e-6,
        cache_read: 0.006e-6,
        long_context: None,
    },
    successor: None,
    follows_row: false,
    flat_in_fast_mode: false,
    vendor: "deepseek",
};

const GEMINI_DECEMBER_2026_MS: i64 = 1_796_083_200_000;
const GEMINI_JANUARY_2027_MS: i64 = 1_798_761_600_000;

const fn date_step(
    vendor: &'static str,
    cutoff_ms: i64,
    before: ScheduledRates,
    after: ScheduledRates,
) -> PricingSchedule {
    PricingSchedule {
        cutoff_ms,
        peak_weekdays: 0..=6,
        peak_hours: &[],
        before,
        off_peak: after,
        peak: after,
        successor: None,
        follows_row: false,
        flat_in_fast_mode: false,
        vendor,
    }
}

// NOTE(2026-11-21, #2226): https://ai.google.dev/gemini-api/docs/pricing lists Gemini 4 Argon and Carbon at $2.00 input, $10.00 output and $0.10 cached through November 30, 2026, and $4.00, $20.00 and $0.20 from December 1, 2026. Google names the date but not the time, so the change starts at 00:00 UTC, which bills the higher rate no later than Google does. Implicit caching has no write charge, so writes keep the input rate as the GEMINI cache defaults do.
const GEMINI_4_PRO_TIER: PricingSchedule = date_step(
    "google",
    GEMINI_DECEMBER_2026_MS,
    ScheduledRates {
        input: 2.0e-6,
        output: 10.0e-6,
        cache_create: 2.0e-6,
        cache_read: 0.1e-6,
        long_context: None,
    },
    ScheduledRates {
        input: 4.0e-6,
        output: 20.0e-6,
        cache_create: 4.0e-6,
        cache_read: 0.2e-6,
        long_context: None,
    },
);

// NOTE(2026-11-21, #2226): https://cloud.google.com/vertex-ai/generative-ai/pricing also places Gemini 3.7 Flash, which the Gemini API page does not list, on the same introductory rate and January 1, 2027 step as 3.8 Flash. LiteLLM's `gemini/gemini-3.7-flash` row carries the introductory rate, so 3.7 Flash shares this schedule.
// NOTE(2026-11-21, #2226): https://ai.google.dev/gemini-api/docs/pricing lists Gemini 3.8 Flash and 3.6 Flash at $0.75 input, $3.75 output and $0.075 cached through December 31, 2026, and $1.50, $7.50 and $0.15 from January 1, 2027. The change starts at 00:00 UTC for the same reason as Gemini 4.
const GEMINI_FLASH_2027: PricingSchedule = date_step(
    "google",
    GEMINI_JANUARY_2027_MS,
    ScheduledRates {
        input: 0.75e-6,
        output: 3.75e-6,
        cache_create: 0.75e-6,
        cache_read: 0.075e-6,
        long_context: None,
    },
    ScheduledRates {
        input: 1.5e-6,
        output: 7.5e-6,
        cache_create: 1.5e-6,
        cache_read: 0.15e-6,
        long_context: None,
    },
);

// NOTE(2026-11-21, #2226): https://ai.google.dev/gemini-api/docs/deprecations and the pricing page state that from December 1, 2026 every `gemini-2.5-pro` request routes to `gemini-3.8-flash` and is billed at Gemini 3.8 Flash rates. Until then it bills Google's published $1.25 input, $10.00 output and $0.125 cached, with the whole-request tier of $2.50, $15.00 and $0.25 above 200K, and from then on it follows the 3.8 Flash schedule.
const GEMINI_2_5_PRO: PricingSchedule = PricingSchedule {
    cutoff_ms: GEMINI_DECEMBER_2026_MS,
    peak_weekdays: 0..=6,
    peak_hours: &[],
    before: ScheduledRates {
        input: 1.25e-6,
        output: 10.0e-6,
        cache_create: 1.25e-6,
        cache_read: 0.125e-6,
        long_context: Some(LongContext {
            threshold: 200_000,
            mode: LongContextMode::WholeRequest,
            rates: LongContextRates {
                input: Some(2.5e-6),
                output: Some(15.0e-6),
                cache_create: Some(2.5e-6),
                cache_create_1h: None,
                cache_read: Some(0.25e-6),
            },
        }),
    },
    off_peak: ScheduledRates {
        input: 0.75e-6,
        output: 3.75e-6,
        cache_create: 0.75e-6,
        cache_read: 0.075e-6,
        long_context: None,
    },
    peak: ScheduledRates {
        input: 0.75e-6,
        output: 3.75e-6,
        cache_create: 0.75e-6,
        cache_read: 0.075e-6,
        long_context: None,
    },
    successor: Some(Successor {
        from_ms: GEMINI_JANUARY_2027_MS,
        schedule: &GEMINI_FLASH_2027,
    }),
    follows_row: false,
    flat_in_fast_mode: false,
    vendor: "google",
};

// NOTE(2026-11-21, #2226): The same pages state that from December 1, 2026 every `gemini-2.5-flash` request routes to `gemini-3.5-flash-lite` and is billed at Gemini 3.5 Flash-Lite rates, listed as $0.30 input, $2.50 output and $0.03 cached. Until then it bills Gemini 2.5 Flash's published rates, which are the same.
const GEMINI_2_5_FLASH: PricingSchedule = PricingSchedule {
    cutoff_ms: GEMINI_DECEMBER_2026_MS,
    peak_weekdays: 0..=6,
    peak_hours: &[],
    before: ScheduledRates {
        input: 0.3e-6,
        output: 2.5e-6,
        cache_create: 0.3e-6,
        cache_read: 0.03e-6,
        long_context: None,
    },
    off_peak: ScheduledRates {
        input: 0.3e-6,
        output: 2.5e-6,
        cache_create: 0.3e-6,
        cache_read: 0.03e-6,
        long_context: None,
    },
    peak: ScheduledRates {
        input: 0.3e-6,
        output: 2.5e-6,
        cache_create: 0.3e-6,
        cache_read: 0.03e-6,
        long_context: None,
    },
    successor: None,
    follows_row: false,
    flat_in_fast_mode: false,
    vendor: "google",
};

// NOTE(2026-11-21, #2226): https://ai.google.dev/gemini-api/docs/pricing lists Gemini 3.8 Flash TTS at $0.50 text input and $9.00 audio output through December 31, 2026 and $1.00 and $18.00 from January 1, 2027. Speech generation lists no cache rate, so cache fields keep the input rate for writes and the Gemini 0.1x read default.
const GEMINI_3_8_FLASH_TTS: PricingSchedule = date_step(
    "google",
    GEMINI_JANUARY_2027_MS,
    ScheduledRates {
        input: 0.5e-6,
        output: 9.0e-6,
        cache_create: 0.5e-6,
        cache_read: 0.05e-6,
        long_context: None,
    },
    ScheduledRates {
        input: 1.0e-6,
        output: 18.0e-6,
        cache_create: 1.0e-6,
        cache_read: 0.1e-6,
        long_context: None,
    },
);

// NOTE(2026-11-21, #2226): The same page lists Gemini 3.8 Flash-Lite TTS at $0.50 text input and $6.00 audio output through December 31, 2026 and $1.00 and $12.00 from January 1, 2027. Cache fields follow the Gemini 3.8 Flash TTS schedule.
const GEMINI_3_8_FLASH_LITE_TTS: PricingSchedule = date_step(
    "google",
    GEMINI_JANUARY_2027_MS,
    ScheduledRates {
        input: 0.5e-6,
        output: 6.0e-6,
        cache_create: 0.5e-6,
        cache_read: 0.05e-6,
        long_context: None,
    },
    ScheduledRates {
        input: 1.0e-6,
        output: 12.0e-6,
        cache_create: 1.0e-6,
        cache_read: 0.1e-6,
        long_context: None,
    },
);

// NOTE(2026-11-21, #2226): The same page lists Gemini Robotics-ER 2 Preview and its streaming preview at $1.00 input, $5.00 output and $0.10 cached through December 31, 2026 and $2.00, $10.00 and $0.20 from January 1, 2027. The streaming preview lists no caching, so it shares the preview's rates.
const GEMINI_ROBOTICS_ER_2: PricingSchedule = date_step(
    "google",
    GEMINI_JANUARY_2027_MS,
    ScheduledRates {
        input: 1.0e-6,
        output: 5.0e-6,
        cache_create: 1.0e-6,
        cache_read: 0.1e-6,
        long_context: None,
    },
    ScheduledRates {
        input: 2.0e-6,
        output: 10.0e-6,
        cache_create: 2.0e-6,
        cache_read: 0.2e-6,
        long_context: None,
    },
);

// NOTE(2026-11-21, #2227): xAI listed grok-code-fast-1 as its own model at $0.20 input, $0.02 cached and $1.50 output per 1M with no long-context rate in its console price data, last at https://web.archive.org/web/20260515145912/https://docs.x.ai/developers/pricing, and as an alias of grok-build-0.1 at $1.00 / $0.20 / $2.00, and $2.00 / $0.40 / $4.00 at 200K and above, from https://web.archive.org/web/20260521081415/https://docs.x.ai/developers/pricing on. xAI publishes no switch date, so the new rates start at the last capture that still shows the old ones (the earliest instant they can apply), which bills the few days in between at the higher rate. xAI bills no cache writes, so a write costs the input rate.
const GROK_CODE_FAST_1_AS_GROK_BUILD: ScheduledRates = ScheduledRates {
    input: 1e-6,
    output: 2e-6,
    cache_create: 1e-6,
    cache_read: 0.2e-6,
    long_context: Some(LongContext {
        threshold: XAI_LONG_CONTEXT_THRESHOLD,
        mode: LongContextMode::WholeRequest,
        rates: LongContextRates {
            input: Some(2e-6),
            output: Some(4e-6),
            cache_create: Some(2e-6),
            cache_create_1h: None,
            cache_read: Some(0.4e-6),
        },
    }),
};
const GROK_CODE_FAST_1: PricingSchedule = PricingSchedule {
    cutoff_ms: 1_778_857_152_000,
    peak_weekdays: 1..=5,
    peak_hours: &[],
    before: ScheduledRates {
        input: 0.2e-6,
        output: 1.5e-6,
        cache_create: 0.2e-6,
        cache_read: 0.02e-6,
        long_context: None,
    },
    off_peak: GROK_CODE_FAST_1_AS_GROK_BUILD,
    peak: GROK_CODE_FAST_1_AS_GROK_BUILD,
    successor: None,
    follows_row: false,
    flat_in_fast_mode: false,
    vendor: "xai",
};

const OPENAI_JULY_30_2026_MS: i64 = 1_785_369_600_000;
const OPENAI_AUGUST_21_2026_MS: i64 = 1_787_270_400_000;
const OPENAI_DECEMBER_2026_MS: i64 = 1_796_083_200_000;
const ANTHROPIC_OCTOBER_7_2026_MS: i64 = 1_791_331_200_000;

const fn openai_gpt_5_6(input: f64, output: f64) -> ScheduledRates {
    let cache_create = input * OPENAI_GPT_5_6.write_x;
    let cache_read = input * OPENAI_GPT_5_6.read_x;
    ScheduledRates {
        input,
        output,
        cache_create,
        cache_read,
        long_context: Some(whole_request(
            272_000,
            [
                input * 2.0,
                output * 1.5,
                cache_create * 2.0,
                input * OPENAI_GPT_5_6.write_1h_x * 2.0,
                cache_read * 2.0,
            ],
        )),
    }
}

// NOTE(2026-12-25, #2822): OpenAI cut GPT-5.6 Terra by 20% and GPT-5.6 Luna by 80% on July 30, 2026 (https://developers.openai.com/api/docs/changelog), to $2 / $12 and $0.20 / $1.20. It names no hour, so the change starts at 00:00 UTC. Every GPT-5.6 model bills a whole request over 272K input tokens at 2x input and 1.5x output, on its model page under https://developers.openai.com/api/docs/models.
const GPT_5_6_TERRA: PricingSchedule = date_step(
    "openai",
    OPENAI_JULY_30_2026_MS,
    openai_gpt_5_6(2.5e-6, 15e-6),
    openai_gpt_5_6(2e-6, 12e-6),
);
const GPT_5_6_LUNA: PricingSchedule = date_step(
    "openai",
    OPENAI_JULY_30_2026_MS,
    openai_gpt_5_6(1e-6, 6e-6),
    openai_gpt_5_6(0.2e-6, 1.2e-6),
);

// NOTE(2026-12-25, #2822): GPT-5.6 Sol cost $4 / $20 instead of $5 / $30 from August 21, 2026 (https://developers.openai.com/api/docs/changelog). OpenAI's sources disagree on November 30: its pricing page offered the promotion "until November 30, 2026" and still listed it on December 1 (https://web.archive.org/web/20261201093454/https://developers.openai.com/api/docs/pricing), while its November 4 email to customers said standard pricing starts on November 30 (https://drag.email/updates/openai/gpt-5-6-sol-promo-ending). Neither gives an hour. The list price returns here at 00:00 UTC on December 1, an estimate that follows the pricing page.
const GPT_5_6_SOL_LIST: ScheduledRates = openai_gpt_5_6(5e-6, 30e-6);
const GPT_5_6_SOL_PROMOTION: ScheduledRates = openai_gpt_5_6(4e-6, 20e-6);
const GPT_5_6_SOL_AFTER_PROMOTION: PricingSchedule = date_step(
    "openai",
    OPENAI_DECEMBER_2026_MS,
    GPT_5_6_SOL_PROMOTION,
    GPT_5_6_SOL_LIST,
);
const GPT_5_6_SOL: PricingSchedule = PricingSchedule {
    successor: Some(Successor {
        from_ms: OPENAI_DECEMBER_2026_MS,
        schedule: &GPT_5_6_SOL_AFTER_PROMOTION,
    }),
    ..date_step(
        "openai",
        OPENAI_AUGUST_21_2026_MS,
        GPT_5_6_SOL_LIST,
        GPT_5_6_SOL_PROMOTION,
    )
};

// NOTE(2026-12-25, #2822): Anthropic cut Claude Sonnet 5.5 cache reads from $0.20 to $0.10 per 1M on October 7, 2026 and left its other prices unchanged (https://platform.claude.com/docs/en/release-notes/overview). It names no hour, so the change starts at 00:00 UTC.
const CLAUDE_SONNET_5_5: ScheduledRates = ScheduledRates {
    input: 2e-6,
    output: 10e-6,
    cache_create: 2.5e-6,
    cache_read: 0.1e-6,
    long_context: None,
};
const CLAUDE_SONNET_5_5_CACHE_READS: PricingSchedule = date_step(
    "anthropic",
    ANTHROPIC_OCTOBER_7_2026_MS,
    ScheduledRates {
        cache_read: 0.2e-6,
        ..CLAUDE_SONNET_5_5
    },
    CLAUDE_SONNET_5_5,
);

// NOTE(2026-11-21, #2455): A schedule is a vendor's own price list, so on a recorded billing route it applies only to usage that vendor billed itself. These provider IDs name a vendor's own API: DeepSeek's, xAI's, Anthropic's and OpenAI's LiteLLM provider IDs (https://docs.litellm.ai/docs/providers/deepseek, https://docs.litellm.ai/docs/providers/xai, https://docs.litellm.ai/docs/providers/anthropic, https://docs.litellm.ai/docs/providers/openai) and DeepSeek Harness's `deepseek-official` and `deepseek-account` routes. Any other provider ID bills at its own flat rate.
// NOTE(2026-11-21, #2226): Google's Gemini Developer API is recorded as `google` (models.dev, https://models.dev/providers/google) or `gemini` (https://docs.litellm.ai/docs/providers/gemini), and Google bills its dated price changes itself. Vertex AI is not one of them: it is a separate host, routed through `HOSTS_FOLLOWING_VENDOR_PRICES` instead.
// NOTE(2026-11-21, #2226): Vertex AI lists the same dated Gemini price changes as Google's own API at https://cloud.google.com/vertex-ai/generative-ai/pricing. Vertex usage bills Vertex's own listing when the catalogue has one; when it falls back to Google's row, Google's schedule applies so the estimate never bills below Google's rate at the time.
pub(super) static HOSTS_FOLLOWING_VENDOR_PRICES: &[(&str, &str)] = &[("vertex-ai", "google")];

// NOTE(2026-11-21, #2228): `zai-coding-plan` is models.dev's ID for Z.ai's own GLM Coding Plan (https://models.dev/providers/zai-coding-plan, https://docs.z.ai/devpack/overview). It names Z.ai itself, not a host in front of it.
// NOTE(2026-12-26, #2888): `openai-codex` is OpenAI's own Codex OAuth/API provider ID recorded by pi, openclaw, and hermes. It names OpenAI itself, so OpenAI's dated schedules apply.
pub(super) static DIRECT_BILLING_PROVIDERS: &[(&str, &str)] = &[
    ("deepseek", "deepseek"),
    ("deepseek-official", "deepseek"),
    ("deepseek-account", "deepseek"),
    ("xai", "xai"),
    ("anthropic", "anthropic"),
    ("openai", "openai"),
    ("openai-codex", "openai"),
    ("google", "google"),
    ("gemini", "google"),
    ("zai-coding-plan", "zai"),
];

pub(super) static SCHEDULES: &[(&str, PricingSchedule)] = &[
    ("deepseek-flash", DEEPSEEK_FLASH),
    ("deepseek-v4-flash", DEEPSEEK_V4_FLASH),
    // NOTE(2026-11-20, #2401): DeepSeek's August 21, 2026 V4 Flash Vision Exp release prices only image tokens at V4-Flash rates: https://api-docs.deepseek.com/news/news260821/. The alias therefore shares the V4 Flash schedule, including the September 10, 2026 handoff.
    ("deepseek-v4-flash-vision-exp", DEEPSEEK_V4_FLASH),
    ("deepseek-v4-pro", DEEPSEEK_V4_PRO),
    ("claude-sonnet-4-6", SONNET_4_6_1M_BETA),
    ("claude-opus-4-6", OPUS_4_6_1M_BETA),
    ("claude-sonnet-5-5", CLAUDE_SONNET_5_5_CACHE_READS),
    ("gpt-5-6", GPT_5_6_SOL),
    ("gpt-5-6-sol", GPT_5_6_SOL),
    ("gpt-5-6-terra", GPT_5_6_TERRA),
    ("gpt-5-6-luna", GPT_5_6_LUNA),
    ("grok-code-fast-1", GROK_CODE_FAST_1),
    ("grok-code-fast", GROK_CODE_FAST_1),
    ("grok-code-fast-1-0825", GROK_CODE_FAST_1),
    ("gemini-4-argon", GEMINI_4_PRO_TIER),
    ("gemini-4-carbon", GEMINI_4_PRO_TIER),
    ("gemini-3-8-flash", GEMINI_FLASH_2027),
    ("gemini-3-7-flash", GEMINI_FLASH_2027),
    ("gemini-3-6-flash", GEMINI_FLASH_2027),
    ("gemini-2-5-pro", GEMINI_2_5_PRO),
    ("gemini-2-5-flash", GEMINI_2_5_FLASH),
    ("gemini-3-8-flash-tts", GEMINI_3_8_FLASH_TTS),
    ("gemini-3-8-flash-lite-tts", GEMINI_3_8_FLASH_LITE_TTS),
    ("gemini-robotics-er-2-preview", GEMINI_ROBOTICS_ER_2),
    (
        "gemini-robotics-er-2-streaming-preview",
        GEMINI_ROBOTICS_ER_2,
    ),
];
