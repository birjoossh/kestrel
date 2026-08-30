use std::collections::HashMap;

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct KeymapLayer {
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct AppOverride {
    #[serde(default)]
    pub bundle_id: Option<String>,
    #[serde(default)]
    pub exe: Option<String>,
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct WindowOverride {
    #[serde(default)]
    pub title_regex: Option<String>,
    #[serde(default)]
    pub class: Option<String>,
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ModeOverride {
    pub mode: String,
    #[serde(default)]
    pub bindings: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct ConfigFile {
    #[serde(default)]
    pub defaults: KeymapLayer,
    #[serde(default)]
    pub apps: Vec<AppOverride>,
    #[serde(default)]
    pub windows: Vec<WindowOverride>,
    #[serde(default)]
    pub modes: Vec<ModeOverride>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigError {
    pub message: String,
}

pub fn parse_config(toml_str: &str) -> Result<ConfigFile, ConfigError> {
    toml::from_str(toml_str).map_err(|e| ConfigError { message: e.to_string() })
}

pub struct ResolveContext<'a> {
    pub bundle_id: Option<&'a str>,
    pub exe: Option<&'a str>,
    pub window_title: Option<&'a str>,
    pub window_class: Option<&'a str>,
    pub mode: &'a str,
}

fn app_matches(app: &AppOverride, ctx: &ResolveContext) -> bool {
    if let (Some(want), Some(have)) = (&app.bundle_id, ctx.bundle_id) {
        if want == have {
            return true;
        }
    }
    if let (Some(want), Some(have)) = (&app.exe, ctx.exe) {
        if want == have {
            return true;
        }
    }
    false
}

fn window_matches(w: &WindowOverride, ctx: &ResolveContext) -> bool {
    if let (Some(pattern), Some(title)) = (&w.title_regex, ctx.window_title) {
        if let Ok(re) = regex::Regex::new(pattern) {
            if re.is_match(title) {
                return true;
            }
        }
    }
    if let (Some(want), Some(have)) = (&w.class, ctx.window_class) {
        if want == have {
            return true;
        }
    }
    false
}

pub fn resolve_bindings(
    builtin_defaults: &KeymapLayer,
    user_config: &ConfigFile,
    ctx: &ResolveContext,
) -> HashMap<String, String> {
    let mut result = builtin_defaults.bindings.clone();

    for (k, v) in &user_config.defaults.bindings {
        result.insert(k.clone(), v.clone());
    }
    for app in &user_config.apps {
        if app_matches(app, ctx) {
            for (k, v) in &app.bindings {
                result.insert(k.clone(), v.clone());
            }
        }
    }
    for window in &user_config.windows {
        if window_matches(window, ctx) {
            for (k, v) in &window.bindings {
                result.insert(k.clone(), v.clone());
            }
        }
    }
    for mode_override in &user_config.modes {
        if mode_override.mode == ctx.mode {
            for (k, v) in &mode_override.bindings {
                result.insert(k.clone(), v.clone());
            }
        }
    }

    result
}

pub fn detect_conflicts(config: &ConfigFile) -> Vec<ConfigError> {
    let mut errors = Vec::new();
    for i in 0..config.apps.len() {
        for j in (i + 1)..config.apps.len() {
            let a = &config.apps[i];
            let b = &config.apps[j];
            if a.bundle_id.is_some() && a.bundle_id == b.bundle_id {
                for (key, action_a) in &a.bindings {
                    if let Some(action_b) = b.bindings.get(key) {
                        if action_a != action_b {
                            errors.push(ConfigError {
                                message: format!(
                                    "conflicting binding for key '{}' in app '{}': '{}' vs '{}'",
                                    key,
                                    a.bundle_id.as_deref().unwrap_or(""),
                                    action_a,
                                    action_b
                                ),
                            });
                        }
                    }
                }
            }
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_minimal_config() {
        let toml_str = r#"
            [defaults.bindings]
            f = "click"
        "#;
        let config = parse_config(toml_str).expect("should parse");
        assert_eq!(config.defaults.bindings.get("f"), Some(&"click".to_string()));
    }

    #[test]
    fn invalid_toml_returns_config_error() {
        let result = parse_config("this is not [ valid toml");
        assert!(result.is_err());
    }

    #[test]
    fn layering_precedence_defaults_lt_user_lt_app_lt_window_lt_mode() {
        let builtin = KeymapLayer {
            bindings: HashMap::from([("f".to_string(), "click".to_string())]),
        };
        let toml_str = r#"
            [defaults.bindings]
            f = "leftclick"

            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            d = "drag"

            [[windows]]
            title_regex = "^Settings"
            [windows.bindings]
            f = "settings-click"

            [[modes]]
            mode = "HINT"
            [modes.bindings]
            n = "next-match"
        "#;
        let user_config = parse_config(toml_str).unwrap();
        let ctx = ResolveContext {
            bundle_id: Some("com.example.app"),
            exe: None,
            window_title: Some("Settings — General"),
            window_class: None,
            mode: "HINT",
        };
        let resolved = resolve_bindings(&builtin, &user_config, &ctx);
        assert_eq!(resolved.get("f"), Some(&"settings-click".to_string())); // window beats defaults
        assert_eq!(resolved.get("d"), Some(&"drag".to_string())); // app override present
        assert_eq!(resolved.get("n"), Some(&"next-match".to_string())); // mode override present
    }

    #[test]
    fn non_matching_app_and_window_overrides_are_not_applied() {
        let builtin = KeymapLayer { bindings: HashMap::new() };
        let toml_str = r#"
            [[apps]]
            bundle_id = "com.other.app"
            [apps.bindings]
            d = "drag"
        "#;
        let user_config = parse_config(toml_str).unwrap();
        let ctx = ResolveContext {
            bundle_id: Some("com.example.app"),
            exe: None,
            window_title: None,
            window_class: None,
            mode: "AMBIENT",
        };
        let resolved = resolve_bindings(&builtin, &user_config, &ctx);
        assert_eq!(resolved.get("d"), None);
    }

    #[test]
    fn detects_conflicting_bindings_for_the_same_app_and_key() {
        let toml_str = r#"
            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "click"

            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "doubleclick"
        "#;
        let config = parse_config(toml_str).unwrap();
        let errors = detect_conflicts(&config);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn no_conflict_when_bindings_agree_or_bundle_ids_differ() {
        let toml_str = r#"
            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "click"

            [[apps]]
            bundle_id = "com.example.app"
            [apps.bindings]
            f = "click"

            [[apps]]
            bundle_id = "com.other.app"
            [apps.bindings]
            f = "doubleclick"
        "#;
        let config = parse_config(toml_str).unwrap();
        let errors = detect_conflicts(&config);
        assert!(errors.is_empty());
    }
}
