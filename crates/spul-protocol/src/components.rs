//! The `[components]` table of `spul.toml`, mirroring
//! `spec/components.schema.json`. See `spec/components.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The table, as it sits in `spul.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<BTreeMap<String, Component>>,
}

/// One component that `component.mount` can mount alone in a harness page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// The file that exports it, relative to `spul.toml`.
    pub module: String,
    /// The export's name; `default` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    /// What mounts it: the name of a harness Spul has, or a module whose
    /// `mount(root, component, props)` does. See
    /// [`Component::harness()`].
    pub harness: String,
    /// For a harness Spul has: a module whose default export gives the
    /// component what the app around it would, such as its providers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrapper: Option<String>,
    /// What compiles the harness page; found from the package when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundler: Option<Bundler>,
    /// The bundler's configuration file; the one it finds when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<String>,
    /// Stylesheets the harness page loads before mounting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<Vec<String>>,
    /// The test files that mount it; they run as the component's node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<Vec<String>>,
}

/// What compiles a component's harness page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bundler {
    /// The project's own Vite, with its configuration.
    Vite,
    /// The Angular CLI's own builder.
    Angular,
    /// The repository's esbuild.
    Esbuild,
}

/// The harnesses Spul has, by framework.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framework {
    React,
    Vue,
    Svelte,
    Angular,
}

/// What mounts a component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessKind<'a> {
    /// A harness Spul has.
    Named(Framework),
    /// A module of the project's, relative to `spul.toml`.
    Module(&'a str),
}

impl Component {
    /// What mounts it. A word that names no framework is read as a module,
    /// which the schema rejects.
    pub fn harness(&self) -> HarnessKind<'_> {
        match self.harness.as_str() {
            "react" => HarnessKind::Named(Framework::React),
            "vue" => HarnessKind::Named(Framework::Vue),
            "svelte" => HarnessKind::Named(Framework::Svelte),
            "angular" => HarnessKind::Named(Framework::Angular),
            module => HarnessKind::Module(module),
        }
    }

    /// The name of the export to mount.
    pub fn export_name(&self) -> &str {
        self.export.as_deref().unwrap_or("default")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_harness_is_one_of_spuls_or_a_module_of_the_projects() {
        let harness = |name: &str| {
            let table = serde_json::json!({ "module": "src/A.tsx", "harness": name });
            serde_json::from_value::<Component>(table).unwrap()
        };
        for (name, framework) in [
            ("react", Framework::React),
            ("vue", Framework::Vue),
            ("svelte", Framework::Svelte),
            ("angular", Framework::Angular),
        ] {
            assert_eq!(harness(name).harness(), HarnessKind::Named(framework));
        }
        for path in ["test/harness.ts", "react.ts", "./react"] {
            assert_eq!(harness(path).harness(), HarnessKind::Module(path));
        }
    }
}
