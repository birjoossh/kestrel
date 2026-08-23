use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexStrategy {
    EventDriven,
    PollOnIdle,
    EnumerateOnDemand,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct NameOverride {
    pub role: String,
    pub identifier: String,
    pub name: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct RoleRemap {
    pub from_role: String,
    pub to_role: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct AppCatalogEntry {
    pub bundle_id: String,
    pub index_strategy: IndexStrategy,
    #[serde(default)]
    pub known_broken_attributes: Vec<String>,
    #[serde(default)]
    pub name_overrides: Vec<NameOverride>,
    #[serde(default)]
    pub role_remaps: Vec<RoleRemap>,
    #[serde(default)]
    pub chrome_role_hints: Vec<String>,
    #[serde(default)]
    pub content_role_hints: Vec<String>,
    #[serde(default)]
    pub click_escalation_unsafe_roles: Vec<String>,
    #[serde(default)]
    pub default_mode: Option<String>,
    #[serde(default)]
    pub suppressed: bool,
}

pub struct AppCatalog {
    entries: HashMap<String, AppCatalogEntry>,
}

impl AppCatalog {
    pub fn from_entries(entries: Vec<AppCatalogEntry>) -> Self {
        let map = entries.into_iter().map(|e| (e.bundle_id.clone(), e)).collect();
        AppCatalog { entries: map }
    }

    pub fn lookup(&self, bundle_id: &str) -> Option<&AppCatalogEntry> {
        self.entries.get(bundle_id)
    }

    pub fn name_override_for(&self, bundle_id: &str, role: &str, identifier: &str) -> Option<&str> {
        self.lookup(bundle_id)?
            .name_overrides
            .iter()
            .find(|o| o.role == role && o.identifier == identifier)
            .map(|o| o.name.as_str())
    }

    pub fn is_click_escalation_safe(&self, bundle_id: &str, role: &str) -> bool {
        match self.lookup(bundle_id) {
            Some(entry) => !entry.click_escalation_unsafe_roles.iter().any(|r| r == role),
            None => true,
        }
    }

    pub fn resolved_role(&self, bundle_id: &str, role: &str) -> String {
        match self.lookup(bundle_id) {
            Some(entry) => entry
                .role_remaps
                .iter()
                .find(|r| r.from_role == role)
                .map(|r| r.to_role.clone())
                .unwrap_or_else(|| role.to_string()),
            None => role.to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct CatalogFile {
    #[serde(default)]
    entries: Vec<AppCatalogEntry>,
}

pub fn parse_catalog(toml_str: &str) -> Result<Vec<AppCatalogEntry>, String> {
    let file: CatalogFile = toml::from_str(toml_str).map_err(|e| e.to_string())?;
    Ok(file.entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entry() -> AppCatalogEntry {
        AppCatalogEntry {
            bundle_id: "com.example.app".to_string(),
            index_strategy: IndexStrategy::EventDriven,
            known_broken_attributes: vec!["AXValue".to_string()],
            name_overrides: vec![NameOverride {
                role: "AXButton".to_string(),
                identifier: "toolbar-1".to_string(),
                name: "Archive".to_string(),
            }],
            role_remaps: vec![RoleRemap {
                from_role: "AXGenericElement".to_string(),
                to_role: "AXButton".to_string(),
            }],
            chrome_role_hints: vec!["AXToolbar".to_string()],
            content_role_hints: vec!["AXWebArea".to_string()],
            click_escalation_unsafe_roles: vec!["AXDragHandle".to_string()],
            default_mode: Some("AMBIENT".to_string()),
            suppressed: false,
        }
    }

    #[test]
    fn lookup_finds_known_app_and_misses_unknown_app() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert!(catalog.lookup("com.example.app").is_some());
        assert!(catalog.lookup("com.unknown.app").is_none());
    }

    #[test]
    fn name_override_matches_role_and_identifier() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert_eq!(
            catalog.name_override_for("com.example.app", "AXButton", "toolbar-1"),
            Some("Archive")
        );
        assert_eq!(
            catalog.name_override_for("com.example.app", "AXButton", "toolbar-2"),
            None
        );
    }

    #[test]
    fn click_escalation_unsafe_for_listed_role_only() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert!(!catalog.is_click_escalation_safe("com.example.app", "AXDragHandle"));
        assert!(catalog.is_click_escalation_safe("com.example.app", "AXButton"));
    }

    #[test]
    fn click_escalation_defaults_to_safe_for_unknown_app() {
        let catalog = AppCatalog::from_entries(vec![]);
        assert!(catalog.is_click_escalation_safe("com.unknown.app", "AXButton"));
    }

    #[test]
    fn resolved_role_applies_remap_or_identity() {
        let catalog = AppCatalog::from_entries(vec![sample_entry()]);
        assert_eq!(
            catalog.resolved_role("com.example.app", "AXGenericElement"),
            "AXButton"
        );
        assert_eq!(catalog.resolved_role("com.example.app", "AXLink"), "AXLink");
    }

    #[test]
    fn parse_catalog_reads_toml_entries() {
        let toml_str = r#"
            [[entries]]
            bundle_id = "com.example.app"
            index_strategy = "event_driven"
        "#;
        let entries = parse_catalog(toml_str).expect("should parse");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].bundle_id, "com.example.app");
        assert_eq!(entries[0].index_strategy, IndexStrategy::EventDriven);
    }
}
