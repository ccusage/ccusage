# ccusage-config

Configuration loading and validation. Run `just schema` for changes to the
published editor schema.

An explicit `--config` request names one file. Discovery can try several
candidates. The [reader](src/config/discovery.rs) returns the chosen
path and origin with the configuration or error, so only a discovered
configuration can fall back to warnings on the statusline. Help, version
and telemetry commands issue no configuration request.

## Build layer

Keep configuration and `schemars` outside the cached foundation and adapter
layers.
