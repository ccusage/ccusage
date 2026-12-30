use ccusage_cli::{
    AGENTS, AgentCommandKind, AgentId, AgentReportKind, CodexSpeed, SessionLength, SharedArgs,
    SortOrder, StatuslineArgs, WeekDay,
};
use schemars::{
    JsonSchema,
    r#gen::{SchemaGenerator, SchemaSettings},
};
use serde_json::{Map, Value, json};

use super::{
    BlocksSpecificOptions, ClaudeOptions, CodexOptions, DailySpecificOptions, OpenClawOptions,
    PiOptions, PiStoreConfig, SharedOptions, StatuslineSpecificOptions, WeeklySpecificOptions,
};

type OptionSets<'a> = &'a [&'a Map<String, Value>];

pub fn generate_config_schema_json() -> serde_json::Result<String> {
    let mut generator = SchemaSettings::draft07()
        .with(|settings| settings.option_add_null_type = false)
        .into_generator();
    let shared_args = SharedArgs::with_defaults();
    let statusline_args = StatuslineArgs::default();
    let mut shared = option_properties::<SharedOptions>(&mut generator)?;
    shared.insert("all".to_string(), legacy_all_schema());
    set_defaults(
        &mut shared,
        &[
            ("json", json!(shared_args.json)),
            ("mode", serde_json::to_value(shared_args.mode)?),
            ("debug", json!(shared_args.debug)),
            ("debugSamples", json!(shared_args.debug_samples)),
            ("breakdown", json!(shared_args.breakdown)),
            ("offline", json!(shared_args.offline)),
            ("noOffline", json!(false)),
            ("color", json!(false)),
            ("noColor", json!(false)),
            ("compact", json!(shared_args.compact)),
            ("singleThread", json!(shared_args.single_thread)),
            ("noCost", json!(shared_args.no_cost)),
            ("stats", json!(shared_args.stats)),
        ],
    );
    let daily = option_properties::<DailySpecificOptions>(&mut generator)?;
    let weekly = option_properties::<WeeklySpecificOptions>(&mut generator)?;
    let mut blocks = option_properties::<BlocksSpecificOptions>(&mut generator)?;
    set_defaults(
        &mut blocks,
        &[("sessionLength", json!(SessionLength::DEFAULT.as_hours()))],
    );
    let mut statusline = option_properties::<StatuslineSpecificOptions>(&mut generator)?;
    set_defaults(
        &mut statusline,
        &[
            ("noOffline", json!(false)),
            (
                "visualBurnRate",
                serde_json::to_value(statusline_args.visual_burn_rate)?,
            ),
            (
                "costSource",
                serde_json::to_value(statusline_args.cost_source)?,
            ),
            ("cache", json!(statusline_args.cache)),
            ("noCache", json!(false)),
            ("refreshInterval", json!(statusline_args.refresh_interval)),
            (
                "contextLowThreshold",
                json!(statusline_args.context_thresholds.low()),
            ),
            (
                "contextMediumThreshold",
                json!(statusline_args.context_thresholds.medium()),
            ),
            ("debug", json!(statusline_args.debug)),
        ],
    );
    let claude = option_properties::<ClaudeOptions>(&mut generator)?;
    let mut codex = option_properties::<CodexOptions>(&mut generator)?;
    set_defaults(
        &mut codex,
        &[("speed", serde_json::to_value(CodexSpeed::default())?)],
    );
    let pi = option_properties::<PiOptions>(&mut generator)?;
    let openclaw = option_properties::<OpenClawOptions>(&mut generator)?;
    let pi_stores = serde_json::to_value(Vec::<PiStoreConfig>::json_schema(&mut generator))?;

    let report_section = |options: OptionSets<'_>,
                          report: AgentReportKind,
                          week_start: WeekDay|
     -> serde_json::Result<Value> {
        let mut section = option_section(options);
        if report == AgentReportKind::Weekly {
            section = with_options(section, &weekly);
            section = with_defaults(
                section,
                &[("startOfWeek", serde_json::to_value(week_start)?)],
            );
        }
        Ok(with_defaults(
            section,
            &[(
                "order",
                serde_json::to_value(SortOrder::for_report(report, shared_args.order))?,
            )],
        ))
    };
    let extra_section = |kind| -> serde_json::Result<Value> {
        Ok(match kind {
            AgentCommandKind::Blocks(_) => with_defaults(
                option_section(&[&shared, &claude, &blocks]),
                &[(
                    "order",
                    serde_json::to_value(shared_args.order.unwrap_or_default())?,
                )],
            ),
            AgentCommandKind::ClaudeStatusline {
                offline_by_default, ..
            } => with_defaults(
                option_section(&[&statusline]),
                &[("offline", json!(offline_by_default))],
            ),
            AgentCommandKind::CodexStatusline {
                offline_by_default, ..
            } => codex_statusline_section(&shared, &codex, offline_by_default)?,
        })
    };

    let report_commands =
        |options: OptionSets<'_>, daily_options: OptionSets<'_>, week_start: WeekDay| {
            AgentReportKind::ALL
                .into_iter()
                .map(|report| {
                    let options = match report {
                        AgentReportKind::Daily => daily_options,
                        AgentReportKind::Weekly
                        | AgentReportKind::Monthly
                        | AgentReportKind::Session => options,
                    };
                    Ok((
                        report.name().to_string(),
                        report_section(options, report, week_start)?,
                    ))
                })
                .collect::<serde_json::Result<Map<_, _>>>()
        };
    let claude_options: OptionSets<'_> = &[&shared, &claude];
    let claude_daily_options: OptionSets<'_> = &[&shared, &claude, &daily];

    let mut root_commands = report_commands(
        claude_options,
        claude_daily_options,
        WeekDay::DEFAULT_WEEK_START,
    )?;
    for command in AgentId::Claude.spec().extra_commands {
        root_commands.insert(command.name.to_string(), extra_section(command.kind)?);
    }

    let mut agent_schemas = Vec::new();
    for agent in AGENTS {
        let (options, daily_options, week_start): (OptionSets<'_>, OptionSets<'_>, _) =
            match agent.name {
                "claude" => (
                    claude_options,
                    claude_daily_options,
                    WeekDay::CLAUDE_WEEK_START,
                ),
                "codex" => (
                    &[&shared, &codex],
                    &[&shared, &codex],
                    WeekDay::DEFAULT_WEEK_START,
                ),
                "pi" => (
                    &[&shared, &pi],
                    &[&shared, &pi],
                    WeekDay::DEFAULT_WEEK_START,
                ),
                "openclaw" => (
                    &[&shared, &openclaw],
                    &[&shared, &openclaw],
                    WeekDay::DEFAULT_WEEK_START,
                ),
                _ => (&[&shared], &[&shared], WeekDay::DEFAULT_WEEK_START),
            };
        let mut commands = report_commands(options, daily_options, week_start)?;
        if agent.name == "claude" {
            let order = &mut commands[AgentReportKind::Session.name()]["properties"]["order"];
            order
                .as_object_mut()
                .expect("option schema is an object")
                .remove("default");
            order["description"] = json!(
                "Sort order. Defaults to `desc` (highest cost first) for the session list and `asc` (oldest first) for `--id` entries."
            );
        }
        for command in agent.extra_commands {
            commands.insert(command.name.to_string(), extra_section(command.kind)?);
        }
        let defaults = if agent.name == "claude" {
            option_section(&[&shared, &claude, &daily, &weekly, &blocks, &statusline])
        } else {
            with_options(option_section(options), &weekly)
        };
        let mut defaults = with_agreed_defaults(defaults, commands.values());
        defaults["properties"]["order"]["description"] = json!(SPLIT_ORDER_DEFAULTS);
        agent_schemas.push((agent, defaults, commands));
    }
    let split_week_start = json!(format!(
        "First day of week for weekly grouping. Defaults to `{}` for `ccusage claude weekly` and `{}` for every other weekly report.",
        serde_json::to_value(WeekDay::CLAUDE_WEEK_START)?
            .as_str()
            .expect("week day serializes as a string"),
        serde_json::to_value(WeekDay::DEFAULT_WEEK_START)?
            .as_str()
            .expect("week day serializes as a string"),
    ));
    let mut root_defaults = with_agreed_defaults(
        with_options(option_section(claude_options), &weekly),
        std::iter::once(&root_commands)
            .chain(agent_schemas.iter().map(|(_, _, commands)| commands))
            .flat_map(Map::values),
    );
    root_defaults["properties"]["startOfWeek"]["description"] = split_week_start.clone();
    root_defaults["properties"]["order"]["description"] = json!(SPLIT_ORDER_DEFAULTS);
    let report_names = AgentReportKind::ALL.map(AgentReportKind::name);
    let root_commands = root_commands
        .iter()
        .map(|(name, section)| {
            let covered: &[&str] = if report_names.contains(&name.as_str()) {
                &report_names
            } else {
                &[name.as_str()]
            };
            let mut section = with_agreed_defaults(
                section.clone(),
                std::iter::once(&root_commands)
                    .chain(agent_schemas.iter().map(|(_, _, commands)| commands))
                    .flat_map(|commands| covered.iter().filter_map(|name| commands.get(*name))),
            );
            if name == AgentReportKind::Weekly.name() {
                section["properties"]["startOfWeek"]["description"] = split_week_start.clone();
            }
            if covered.len() > 1 {
                section["properties"]["order"]["description"] = json!(
                    "Sort order for every section of the report. Defaults to `desc` (highest cost first) for session sections and `asc` (oldest first) for daily, weekly and monthly sections."
                );
            }
            (name.clone(), section)
        })
        .collect::<Map<_, _>>();

    let mut properties = Map::from_iter([
        (
            "$schema".to_string(),
            json!({
                "description": "JSON Schema URL for validation and autocomplete.", "type": "string"
            }),
        ),
        (
            "defaults".to_string(),
            described(
                root_defaults,
                "Default values for all-agent reports and legacy Claude commands.",
            ),
        ),
        (
            "commands".to_string(),
            described(
                object_schema(root_commands),
                "Command-specific configuration for all-agent reports.",
            ),
        ),
    ]);
    for (agent, defaults, commands) in agent_schemas {
        let mut agent_properties = Map::from_iter([
            ("defaults".to_string(), defaults),
            ("commands".to_string(), object_schema(commands)),
        ]);
        if agent.name == "pi" {
            agent_properties.insert(
                "stores".to_string(),
                described(
                    pi_stores.clone(),
                    "Additional named pi-format session stores included in all-agent reports.",
                ),
            );
        }
        let label = match agent.name {
            "copilot" => "GitHub Copilot CLI",
            "hermes" => "Hermes Agent",
            "grok" => "Grok Build CLI",
            "gemini" => "Gemini CLI",
            _ => agent.label,
        };
        properties.insert(
            agent.name.to_string(),
            described(
                object_schema(agent_properties),
                &format!("{label} configuration."),
            ),
        );
    }

    let mut schema = object_schema(properties);
    schema["$schema"] = json!("https://json-schema.org/draft-07/schema#");
    schema["title"] = json!("ccusage Configuration");
    schema["description"] = json!("Configuration file for ccusage");
    schema["definitions"] = serde_json::to_value(generator.definitions())?;
    enrich_schema(&mut schema);
    inline_schema_references(&mut schema);
    wrap_root_schema(&mut schema);
    add_agent_command_references(&mut schema);
    schema["examples"] = json!([example_config()]);
    let mut json = tab_indent_json(&serde_json::to_string_pretty(&schema)?);
    json.push('\n');
    Ok(json)
}

pub(super) fn option_properties<T: JsonSchema>(
    generator: &mut SchemaGenerator,
) -> serde_json::Result<Map<String, Value>> {
    let mut schema = T::json_schema(generator).into_object();
    std::mem::take(&mut schema.object().properties)
        .into_iter()
        .map(|(key, schema)| Ok((key, serde_json::to_value(schema)?)))
        .collect()
}

fn object_schema(properties: Map<String, Value>) -> Value {
    json!({ "type": "object", "properties": properties })
}

fn option_section(sections: &[&Map<String, Value>]) -> Value {
    object_schema(
        sections
            .iter()
            .flat_map(|section| section.iter())
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

fn described(mut schema: Value, description: &str) -> Value {
    schema["description"] = json!(description);
    schema
}

fn with_options(mut section: Value, options: &Map<String, Value>) -> Value {
    section["properties"]
        .as_object_mut()
        .expect("option section has properties")
        .extend(options.clone());
    section
}

fn with_defaults(mut schema: Value, defaults: &[(&str, Value)]) -> Value {
    for (key, default) in defaults {
        schema["properties"][key]["default"] = default.clone();
    }
    schema
}

fn set_defaults(options: &mut Map<String, Value>, defaults: &[(&str, Value)]) {
    for (key, default) in defaults {
        options[*key]["default"] = default.clone();
    }
}

const SPLIT_ORDER_DEFAULTS: &str = "Sort order. Defaults to `desc` (highest cost first) for session lists and `asc` (oldest first) for every other report.";

fn with_agreed_defaults<'a>(
    mut section: Value,
    sections: impl IntoIterator<Item = &'a Value> + Clone,
) -> Value {
    let properties = section["properties"]
        .as_object_mut()
        .expect("option section has properties");
    for (key, property) in properties {
        let mut defaults = sections
            .clone()
            .into_iter()
            .filter_map(|section| section.pointer(&format!("/properties/{key}")))
            .map(|property| property.get("default"));
        let property = property
            .as_object_mut()
            .expect("option schema is an object");
        match defaults.next() {
            Some(Some(first)) if defaults.all(|default| default == Some(first)) => {
                property.insert("default".to_string(), first.clone());
            }
            _ => {
                property.remove("default");
            }
        }
    }
    section
}

pub(super) fn codex_statusline_section(
    shared: &Map<String, Value>,
    codex: &Map<String, Value>,
    offline_by_default: bool,
) -> serde_json::Result<Value> {
    let properties = [
        "json",
        "jq",
        "mode",
        "noCost",
        "since",
        "until",
        "timezone",
        "offline",
        "noOffline",
        "singleThread",
        "pricingOverrides",
    ]
    .into_iter()
    .map(|key| (key, shared))
    .chain([("speed", codex)])
    .map(|(key, options)| {
        let mut schema = options
            .get(key)
            .and_then(Value::as_object)
            .cloned()
            .ok_or_else(|| {
                <serde_json::Error as serde::de::Error>::custom(format!(
                    "missing object schema for Codex statusline option '{key}'"
                ))
            })?;
        schema.remove("description");
        if key == "offline" {
            schema.insert("default".to_string(), json!(offline_by_default));
        }
        Ok((key.to_string(), Value::Object(schema)))
    })
    .collect::<serde_json::Result<_>>()?;
    Ok(object_schema(properties))
}

fn legacy_all_schema() -> Value {
    json!({
        "description": "Accepted for compatibility; all detected supported agents are included by default.",
        "type": "boolean",
    })
}

fn example_config() -> Value {
    json!({
        "$schema": "https://ccusage.com/config-schema.json",
        "defaults": {
            "json": false,
            "timezone": "Asia/Tokyo",
            "pricingOverrides": {
                "[pi] gpt-5.4": {
                    "inputCostPerToken": 0.0000025,
                    "outputCostPerToken": 0.000015,
                    "cacheReadInputTokenCost": 0.00000025
                }
            }
        },
        "claude": {
            "defaults": {
                "mode": "auto"
            },
            "commands": {
                "daily": {
                    "instances": true
                },
                "blocks": {
                    "tokenLimit": "500000"
                }
            }
        },
        "codex": {
            "defaults": {
                "speed": "auto"
            }
        },
        "pi": {
            "stores": [
                {
                    "name": "omp",
                    "path": "~/.omp/agent/sessions"
                }
            ]
        },
        "gemini": {
            "defaults": {
                "offline": true
            }
        }
    })
}

fn tab_indent_json(json: &str) -> String {
    json.lines()
        .map(|line| {
            let spaces = line
                .as_bytes()
                .iter()
                .take_while(|byte| **byte == b' ')
                .count();
            let mut formatted = "\t".repeat(spaces / 2);
            formatted.push_str(&line[spaces..]);
            formatted
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn enrich_schema(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(description) = map.get("description").cloned() {
                map.entry("markdownDescription".to_string())
                    .or_insert(description);
            }
            if map.contains_key("properties") {
                map.entry("additionalProperties".to_string())
                    .or_insert(Value::Bool(false));
            }
            for child in map.values_mut() {
                enrich_schema(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                enrich_schema(child);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn inline_schema_references(schema: &mut Value) {
    let definitions = schema
        .get("definitions")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    inline_schema_value(schema, &definitions);
}

fn inline_schema_value(value: &mut Value, definitions: &Map<String, Value>) {
    match value {
        Value::Object(map) => {
            inline_ref(map, definitions);
            inline_all_of(map, definitions);
            for child in map.values_mut() {
                inline_schema_value(child, definitions);
            }
        }
        Value::Array(values) => {
            for child in values {
                inline_schema_value(child, definitions);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn inline_ref(map: &mut Map<String, Value>, definitions: &Map<String, Value>) {
    let Some(reference) = map.remove("$ref") else {
        return;
    };
    let Some(reference) = reference.as_str() else {
        return;
    };
    let Some(definition_name) = reference.strip_prefix("#/definitions/") else {
        return;
    };
    let Some(Value::Object(definition)) = definitions.get(definition_name).cloned() else {
        return;
    };

    let existing = std::mem::take(map);
    for (key, value) in definition {
        map.insert(key, value);
    }
    for (key, value) in existing {
        map.insert(key, value);
    }
}

fn inline_all_of(map: &mut Map<String, Value>, definitions: &Map<String, Value>) {
    let Some(Value::Array(items)) = map.remove("allOf") else {
        return;
    };
    for mut item in items {
        inline_schema_value(&mut item, definitions);
        let Value::Object(item) = item else {
            continue;
        };
        merge_schema_object(map, item);
    }
}

fn merge_schema_object(target: &mut Map<String, Value>, source: Map<String, Value>) {
    for (key, value) in source {
        if key == "properties" {
            let target_properties = target
                .entry(key)
                .or_insert_with(|| Value::Object(Map::new()));
            if let (Some(target), Value::Object(source)) =
                (target_properties.as_object_mut(), value)
            {
                target.extend(source);
            }
            continue;
        }
        target.entry(key).or_insert(value);
    }
}

fn wrap_root_schema(schema: &mut Value) {
    let Value::Object(root) = schema else {
        return;
    };
    root.remove("definitions");
    let mut definitions = Map::new();
    let mut root_definition = Map::new();
    for key in [
        "additionalProperties",
        "description",
        "markdownDescription",
        "properties",
        "type",
    ] {
        if let Some(value) = root.remove(key) {
            root_definition.insert(key.to_string(), value);
        }
    }
    definitions.insert("ccusage-config".to_string(), Value::Object(root_definition));
    root.insert(
        "$ref".to_string(),
        Value::String("#/definitions/ccusage-config".to_string()),
    );
    root.insert("definitions".to_string(), Value::Object(definitions));
}

fn add_agent_command_references(schema: &mut Value) {
    let Some(config) = schema.pointer("/definitions/ccusage-config/properties") else {
        return;
    };
    let keys = config
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(agent, agent_schema)| {
            agent_schema
                .pointer("/properties/commands/properties")
                .and_then(Value::as_object)
                .map(|reports| (agent, reports))
        })
        .flat_map(|(agent, reports)| {
            reports.keys().flat_map(move |report| {
                let reference = json!({
                    "$ref": format!(
                        "#/definitions/ccusage-config/properties/{agent}/properties/commands/properties/{report}"
                    )
                });
                [
                    (format!("{agent} {report}"), reference.clone()),
                    (format!("{agent}:{report}"), reference),
                ]
            })
        })
        .collect::<Vec<_>>();
    if let Some(commands) = schema
        .pointer_mut("/definitions/ccusage-config/properties/commands/properties")
        .and_then(Value::as_object_mut)
    {
        commands.extend(keys);
    }
}
