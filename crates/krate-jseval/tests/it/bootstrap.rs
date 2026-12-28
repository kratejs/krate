// Copy of Go's configEvalBootstrap (internal/config/embed.go), shared by the
// tests and the eval_config example. The real port belongs to krate-config.

/// Go's validatePrefix (internal/config/exec.go).
#[allow(dead_code)]
pub const VALIDATE_PREFIX: &str = "KRATE_CONFIG_VALIDATION_ERROR: ";

/// The synthetic entry module that imports the config `spec`, calls a
/// function-form config with { command, mode, isDev }, awaits it, runs
/// validate() and assigns the result to __krateEvalResult.
pub fn config_eval_bootstrap(spec: &str, command: &str, mode: &str) -> String {
    let is_dev = command == "dev" || mode == "development";
    let q = |s: &str| serde_json::Value::String(s.to_string()).to_string();
    format!(
        r#"function __krateFileURLToPath(u) {{
  var p = String(u).replace(/^file:\/\//, '');
  try {{ p = decodeURIComponent(p); }} catch (e) {{}}
  if (p.charAt(0) === '/' && p.charAt(2) === ':' && /[A-Za-z]/.test(p.charAt(1))) {{ p = p.slice(1); }}
  return p;
}}
function __krateDescribe(e) {{
  if (e && typeof e === 'object') {{
    var m = e.message ? String(e.message) : String(e);
    var name = e.name && e.name !== 'Error' ? e.name + ': ' : '';
    return name + m + (e.stack ? '\n' + String(e.stack) : '');
  }}
  return String(e);
}}
try {{
  var __krateEnv = {{ command: {command}, mode: {mode}, isDev: {is_dev}, dev: {is_dev} }};
  var cfg = await import({spec});
  var config = (cfg && cfg.default) ? cfg.default : cfg;
  // A config that mixes imports with module.exports = cfg exports nothing as
  // ESM; take the CommonJS value instead.
  if (!(cfg && (cfg.default || Object.keys(cfg).length)) && globalThis.module && globalThis.module.exports && Object.keys(globalThis.module.exports).length) {{
    config = globalThis.module.exports.default || globalThis.module.exports;
  }}
  if (typeof config === 'function') {{
    config = config(__krateEnv);
  }}
  config = (await config) || {{}};
  if (Array.isArray(config.plugins)) {{
    for (var i = 0; i < config.plugins.length; i++) {{
      var p = config.plugins[i];
      if (p && typeof p.module === 'string' && p.module.indexOf('file://') === 0) {{ p.module = __krateFileURLToPath(p.module); }}
      var theme = (p && p.options && typeof p.options === 'object') ? p.options.theme : null;
      if (theme && typeof theme === 'object' && typeof theme.module === 'string' && theme.module.indexOf('file://') === 0) {{ theme.module = __krateFileURLToPath(theme.module); }}
    }}
  }}
  if (typeof config.validate === 'function') {{
    try {{
      config.validate(config);
    }} catch (e) {{
      throw new Error('{prefix}' + ((e && e.message) ? e.message : String(e)));
    }}
  }}
  delete config.validate;
  globalThis.{result} = config;
}} catch (e) {{
  globalThis.{error} = __krateDescribe(e);
}}
"#,
        command = q(command),
        mode = q(mode),
        spec = q(spec),
        prefix = VALIDATE_PREFIX,
        result = krate_jseval::RESULT_GLOBAL,
        error = krate_jseval::ERROR_GLOBAL,
    )
}
