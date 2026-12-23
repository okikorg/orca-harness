#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::plugins::*;

    fn raw() -> String {
        TEST_FILE
            .with(|file| file.borrow().clone())
            .expect("config written")
    }

    fn seed(body: &str) {
        TEST_FILE.with(|file| *file.borrow_mut() = Some(body.to_string()));
    }

    #[test]
    fn fresh_installs_use_glyph_without_overwriting_saved_style() {
        use crate::view::glyphs::UiStyle;
        TEST_FILE.with(|file| *file.borrow_mut() = None);
        assert_eq!(UiStyle::stored(), UiStyle::Glyph);
        assert!(
            TEST_FILE.with(|file| file.borrow().is_none()),
            "reading the default must not create config"
        );
        seed(r#"{"theme":"nord"}"#);
        assert_eq!(UiStyle::stored(), UiStyle::Glyph);
        for (saved, expected) in [("minimal", UiStyle::Minimal), ("glyph", UiStyle::Glyph)] {
            save_style(saved).unwrap();
            assert_eq!(UiStyle::stored(), expected);
            assert_eq!(stored_theme().as_deref(), Some("nord"));
        }
    }

    #[test]
    fn subagent_preferences_round_trip_and_preserve_other_config() {
        let saved = orca_harness_tools::SubagentDepth::new(3);
        saved.set_max_steps(36);
        saved.set_timeout_secs(600);
        saved.set_output_chars(16_000);
        saved.set_tool_attempts(5);
        saved.set_retry_backoff_ms(500);
        saved.set_background_limit(8);
        save_key("openai", "sk-1").unwrap();
        save_subagent_settings(&saved).unwrap();

        let loaded = orca_harness_tools::SubagentDepth::new(1);
        load_subagent_settings(&loaded);

        assert_eq!(loaded.get(), 3);
        assert_eq!(loaded.max_steps(), 36);
        assert_eq!(loaded.timeout_secs(), 600);
        assert_eq!(loaded.output_chars(), 16_000);
        assert_eq!(loaded.tool_attempts(), 5);
        assert_eq!(loaded.retry_backoff_ms(), 500);
        assert_eq!(loaded.background_limit(), 8);
        assert_eq!(stored_key("openai").as_deref(), Some("sk-1"));
    }

    #[test]
    fn every_numeric_subagent_setting_round_trips_custom_values() {
        let saved = orca_harness_tools::SubagentDepth::default();
        for field in crate::subagent_settings::NUMERIC {
            (field.write)(&saved, 123_456);
        }
        save_subagent_settings(&saved).unwrap();
        let loaded = orca_harness_tools::SubagentDepth::default();
        load_subagent_settings(&loaded);
        for field in crate::subagent_settings::NUMERIC {
            assert_eq!((field.read)(&loaded), Some(123_456), "{}", field.key);
            if field.unlimited {
                (field.write)(&saved, 0);
            }
        }
        save_subagent_settings(&saved).unwrap();
        load_subagent_settings(&loaded);
        for field in crate::subagent_settings::NUMERIC {
            assert_eq!((field.read)(&loaded), (field.read)(&saved), "{}", field.key);
        }
        seed(r#"{"subagents":{"depth":3,"model_attempts":-1,"max_steps":0}}"#);
        let legacy = orca_harness_tools::SubagentDepth::default();
        load_subagent_settings(&legacy);
        assert_eq!(legacy.get(), 3);
        assert_eq!(legacy.model_attempts(), 0);
        assert_eq!(legacy.model_backoff_ms(), None);
        assert_eq!(legacy.parallel_tools(), None);
        assert_eq!(
            legacy.max_steps(),
            orca_harness_tools::DEFAULT_SUBAGENT_MAX_STEPS
        );
    }

    #[test]
    fn saved_subagent_model_chosen_routes_load_without_a_model_catalog() {
        for route in ["auto", "preference"] {
            seed(&format!(r#"{{"subagents":{{"route":"{route}"}}}}"#));
            let loaded = orca_harness_tools::SubagentDepth::new(1);

            load_subagent_settings(&loaded);

            assert_eq!(loaded.model_route().as_deref(), Some(route));
        }
    }

    #[test]
    fn save_then_load_round_trips_per_provider() {
        assert_eq!(stored_key("openrouter"), None);
        save_key("openrouter", "sk-or-123").unwrap();
        save_key("openai", "sk-456").unwrap();

        assert_eq!(stored_key("openrouter").as_deref(), Some("sk-or-123"));
        assert_eq!(stored_key("openai").as_deref(), Some("sk-456"));
        // Overwriting replaces, and never clobbers the other provider.
        save_key("openrouter", "sk-or-789").unwrap();
        assert_eq!(stored_key("openrouter").as_deref(), Some("sk-or-789"));
        assert_eq!(stored_key("openai").as_deref(), Some("sk-456"));
    }

    #[test]
    fn provider_theme_and_models_round_trip_alongside_keys() {
        assert_eq!(stored_provider(), None);
        assert_eq!(stored_theme(), None);
        assert_eq!(stored_model("openrouter"), None);

        save_key("openrouter", "sk-or-1").unwrap();
        save_provider("openrouter").unwrap();
        save_theme("nord").unwrap();
        save_model("openrouter", "anthropic/claude-sonnet-4").unwrap();
        save_model("local", "qwen3.5:9b").unwrap();

        assert_eq!(stored_provider().as_deref(), Some("openrouter"));
        assert_eq!(stored_theme().as_deref(), Some("nord"));
        assert_eq!(
            stored_model("openrouter").as_deref(),
            Some("anthropic/claude-sonnet-4")
        );
        assert_eq!(stored_model("local").as_deref(), Some("qwen3.5:9b"));
        // Preferences never disturb the keys section.
        assert_eq!(stored_key("openrouter").as_deref(), Some("sk-or-1"));
    }

    #[test]
    fn save_preserves_unknown_fields() {
        seed(r#"{"future_field": true, "api_keys": {"openai": "sk-old"}}"#);
        save_key("openrouter", "sk-or-new").unwrap();
        save_theme("mono").unwrap();

        let root: Value = serde_json::from_str(&raw()).unwrap();
        assert_eq!(root["future_field"], true);
        assert_eq!(root["api_keys"]["openai"], "sk-old");
        assert_eq!(root["api_keys"]["openrouter"], "sk-or-new");
        assert_eq!(root["theme"], "mono");
    }

    #[test]
    fn approvals_are_scoped_per_workspace_and_removable() {
        assert!(stored_approvals("/repo/a").is_empty());

        save_approval("/repo/a", "shell").unwrap();
        save_approval("/repo/a", "write_file").unwrap();
        save_approval("/repo/a", "shell").unwrap(); // idempotent
        save_approval("/repo/b", "pykernel").unwrap();

        assert_eq!(stored_approvals("/repo/a"), ["shell", "write_file"]);
        // Trust does not leak across workspaces.
        assert_eq!(stored_approvals("/repo/b"), ["pykernel"]);

        remove_approval("/repo/a", "shell").unwrap();
        assert_eq!(stored_approvals("/repo/a"), ["write_file"]);
        assert_eq!(stored_approvals("/repo/b"), ["pykernel"]);
        // Approvals coexist with the other sections.
        save_key("openai", "sk-1").unwrap();
        assert_eq!(stored_approvals("/repo/a"), ["write_file"]);
    }

    #[test]
    fn extension_overrides_round_trip_and_coexist() {
        assert_eq!(stored_extension("retry"), None);
        save_extension("retry", true).unwrap();
        save_extension("truncation", false).unwrap();
        assert_eq!(stored_extension("retry"), Some(true));
        assert_eq!(stored_extension("truncation"), Some(false));
        // Overwriting flips just the one entry.
        save_extension("retry", false).unwrap();
        assert_eq!(stored_extension("retry"), Some(false));
        assert_eq!(stored_extension("truncation"), Some(false));
        // Non-boolean garbage reads as unset, not as a state.
        seed(r#"{"extensions": {"retry": "yes"}}"#);
        assert_eq!(stored_extension("retry"), None);
    }

    #[test]
    fn skill_overrides_default_on_and_round_trip() {
        // Nothing saved reads as "no override", which callers treat as on.
        assert_eq!(stored_skill_enabled("release"), None);

        save_skill_enabled("release", false).unwrap();
        save_skill_enabled("review", true).unwrap();
        assert_eq!(stored_skill_enabled("release"), Some(false));
        assert_eq!(stored_skill_enabled("review"), Some(true));

        // Re-enabling flips just the one entry, and skills coexist with
        // the other sections.
        save_skill_enabled("release", true).unwrap();
        save_key("openai", "sk-1").unwrap();
        assert_eq!(stored_skill_enabled("release"), Some(true));
        assert_eq!(stored_key("openai").as_deref(), Some("sk-1"));

        // Non-boolean garbage reads as unset, not as a state.
        seed(r#"{"skills": {"release": "off"}}"#);
        assert_eq!(stored_skill_enabled("release"), None);
    }

    /// A (name, command, enabled) view of the stored servers.
    #[cfg(test)]
    fn listed() -> Vec<(String, String, bool)> {
        stored_mcp_servers()
            .into_iter()
            .map(|s| (s.name, s.command, s.enabled))
            .collect()
    }

    #[test]
    fn mcp_invalid_input_never_writes_config() {
        let invalid = [
            ("", "server"),
            (" ", "server"),
            ("bad/name", "server"),
            ("bad.name", "server"),
            ("bad name", "server"),
            ("café", "server"),
            ("-docs", "server"),
            ("--transport", "http docs https://example.com/mcp"),
            ("--url", "https://example.com/mcp"),
            ("docs", ""),
            ("docs", "  \t\n"),
            ("docs", "--transport http --url https://example.com/mcp"),
            ("docs", "--url https://example.com/mcp"),
            ("docs", "-x"),
            ("docs", "http://example.com/mcp"),
            ("docs", "  HTTPS://example.com/mcp --header token"),
        ];
        for initial in [
            None,
            Some(r#"{"theme":"nord","mcp":{"docs":{"command":"server","enabled":false}}}"#),
        ] {
            TEST_FILE.with(|file| *file.borrow_mut() = initial.map(str::to_string));
            for (name, command) in invalid {
                let error = crate::config::validate_mcp_server(name, command).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
                assert!(error.to_string().contains("stdio"));
                assert!(error
                    .to_string()
                    .contains("/mcp add docs npx -y mcp-remote"));
                let saved_error = save_mcp_server(name, command).unwrap_err();
                assert_eq!(saved_error.kind(), io::ErrorKind::InvalidInput);
                assert_eq!(saved_error.to_string(), error.to_string());
                TEST_FILE.with(|file| assert_eq!(file.borrow().as_deref(), initial));
            }
        }
    }

    #[test]
    fn mcp_valid_executables_allow_flags_and_url_arguments() {
        for (name, command) in [
            ("docs-2", "npx -y mcp-remote https://example.com/mcp"),
            (
                "_local",
                "./server --transport stdio --url http://localhost/mcp",
            ),
            (
                "Server_1",
                "/usr/local/bin/server --url=https://example.com/mcp",
            ),
            ("123", "uvx mcp-server-fetch"),
        ] {
            crate::config::validate_mcp_server(name, command).unwrap();
            save_mcp_server(name, command).unwrap();
            let server = stored_mcp_servers()
                .into_iter()
                .find(|s| s.name == name)
                .unwrap();
            assert_eq!(server.command, command);
            assert!(server.enabled);
        }
    }

    #[test]
    fn mcp_servers_round_trip_and_are_removable() {
        assert!(stored_mcp_servers().is_empty());

        save_mcp_server("docs", "npx -y some-server /tmp").unwrap();
        save_mcp_server("db", "uvx db-server").unwrap();
        assert_eq!(
            listed(),
            [
                ("db".to_string(), "uvx db-server".to_string(), true),
                (
                    "docs".to_string(),
                    "npx -y some-server /tmp".to_string(),
                    true
                ),
            ]
        );

        // Re-adding a name replaces its command.
        save_mcp_server("docs", "npx -y other-server").unwrap();
        assert_eq!(listed()[1].1, "npx -y other-server");

        remove_mcp_server("docs").unwrap();
        assert_eq!(stored_mcp_servers().len(), 1);
        // Removing an unknown name is a no-op, not an error.
        remove_mcp_server("nope").unwrap();
        assert_eq!(stored_mcp_servers().len(), 1);
        // Servers coexist with the other sections.
        save_key("openai", "sk-1").unwrap();
        assert_eq!(stored_mcp_servers().len(), 1);

        // Blank or unusable commands read as absent, not as servers:
        // a blank string, a number, an object with no command, and an
        // object whose command is blank.
        seed(
            r#"{"mcp": {
                "a": "  ",
                "b": 7,
                "c": "run c",
                "d": {"enabled": true},
                "e": {"command": " "},
                "f": {"command": "run f", "enabled": false}
            }}"#,
        );
        assert_eq!(
            listed(),
            [
                ("c".to_string(), "run c".to_string(), true),
                ("f".to_string(), "run f".to_string(), false),
            ]
        );
    }

    #[test]
    fn plugins_round_trip_in_name_order_and_preserve_unrelated_config() {
        seed(r#"{"future": {"kept": true}}"#);
        save_plugin("zeta", "/plugins/zeta", false).unwrap();
        save_plugin("alpha", "/plugins/alpha", true).unwrap();

        let plugins = stored_plugins();
        assert_eq!(
            plugins,
            [
                RegisteredPlugin {
                    name: "alpha".into(),
                    root: PathBuf::from("/plugins/alpha"),
                    enabled: true,
                },
                RegisteredPlugin {
                    name: "zeta".into(),
                    root: PathBuf::from("/plugins/zeta"),
                    enabled: false,
                },
            ]
        );
        assert_eq!(
            serde_json::from_str::<Value>(&raw()).unwrap()["future"]["kept"],
            true
        );
    }

    #[test]
    fn malformed_plugin_entries_are_skipped_and_valid_entries_can_change_state() {
        seed(
            r#"{"plugins": {
                "missing-root": {"enabled": true},
                "bad-root": {"root": 7, "enabled": false},
                "bad-enabled": {"root": "/plugins/bad", "enabled": "yes"},
                "relative-root": {"root": "plugins/relative", "enabled": false},
                "../escape": {"root": "/plugins/escape", "enabled": true},
                "valid": {"root": "/plugins/valid", "enabled": false}
            }}"#,
        );
        assert_eq!(stored_plugins().len(), 1);
        assert_eq!(stored_plugin("valid").unwrap().name, "valid");
        assert!(stored_plugin("missing-root").is_none());

        assert!(set_plugin_enabled("valid", true).unwrap());
        assert!(stored_plugin("valid").unwrap().enabled);
        assert!(!set_plugin_enabled("unknown", true).unwrap());
        assert!(remove_plugin("valid").unwrap());
        assert!(!remove_plugin("valid").unwrap());
        assert!(stored_plugins().is_empty());
    }

    #[test]
    fn enabling_a_plugin_atomically_canonicalizes_root_and_preserves_unknown_fields() {
        seed(
            r#"{"future":true,"plugins":{"valid":{
                "root":"/plugins/old/../valid","enabled":false,"futureEntry":"kept"
            }}}"#,
        );

        assert!(enable_plugin("valid", Path::new("/plugins/valid")).unwrap());

        let saved: Value = serde_json::from_str(&raw()).unwrap();
        assert_eq!(saved["future"], true);
        assert_eq!(saved["plugins"]["valid"]["root"], "/plugins/valid");
        assert_eq!(saved["plugins"]["valid"]["enabled"], true);
        assert_eq!(saved["plugins"]["valid"]["futureEntry"], "kept");
    }

    #[test]
    fn plugin_data_path_is_beside_config_under_the_plugin_name() {
        let path = plugin_data_path("rl-tools").unwrap();
        assert_eq!(
            path.file_name().and_then(|name| name.to_str()),
            Some("rl-tools")
        );
        assert_eq!(
            path.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str()),
            Some("plugin-data")
        );
    }

    #[test]
    fn plugin_data_directory_creation_is_explicit_and_yields_a_directory() {
        let root = std::env::temp_dir().join(format!(
            "orcacode-plugin-data-portable-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("plugin-data/example");
        assert!(!path.exists());

        create_plugin_data_dir(&path).unwrap();

        assert!(path.is_dir());
        create_plugin_data_dir(&path).unwrap();
        assert!(path.is_dir());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn plugin_data_directory_is_created_lazily_with_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "orcacode-plugin-data-config-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("plugin-data/example");
        assert!(!path.exists());

        create_plugin_data_dir(&path).unwrap();

        assert!(path.is_dir());
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        create_plugin_data_dir(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn toggling_preserves_the_command_and_promotes_the_string_shape() {
        // The bare-string shape written before toggles existed reads as
        // enabled and survives a disable.
        seed(r#"{"mcp": {"docs": "npx -y some-server"}}"#);
        assert_eq!(
            listed(),
            [("docs".into(), "npx -y some-server".into(), true)]
        );

        set_mcp_enabled("docs", false).unwrap();
        assert_eq!(
            listed(),
            [("docs".to_string(), "npx -y some-server".to_string(), false)]
        );

        // Re-saving a disabled server's command keeps it disabled: an
        // edit is not an enable.
        save_mcp_server("docs", "npx -y other-server").unwrap();
        assert_eq!(
            listed(),
            [("docs".to_string(), "npx -y other-server".to_string(), false)]
        );

        set_mcp_enabled("docs", true).unwrap();
        assert!(listed()[0].2);

        // Toggling a name that is not configured is a no-op, not an
        // error and not a new entry.
        set_mcp_enabled("nope", false).unwrap();
        assert_eq!(stored_mcp_servers().len(), 1);
        seed("{}");
        set_mcp_enabled("nope", false).unwrap();
        assert!(stored_mcp_servers().is_empty());
    }

    #[test]
    fn corrupt_config_is_replaced_not_fatal() {
        seed("not json {");
        assert_eq!(stored_key("openai"), None);
        save_key("openai", "sk-new").unwrap();
        assert_eq!(stored_key("openai").as_deref(), Some("sk-new"));
    }

    #[test]
    fn custom_provider_section_round_trips_and_feeds_the_provider() {
        use crate::msg::Provider;
        TEST_FILE.with(|file| *file.borrow_mut() = None);
        assert_eq!(stored_custom_provider(), CustomProvider::default());
        assert_eq!(Provider::Custom.base_url(), "");
        assert_eq!(Provider::Custom.saved_model(), None);

        // A hand-written section: every field is read, blanks are unset.
        seed(
            r#"{"theme":"nord","custom":{"base_url":" https://gw.example/v1 ",
                "api_key":"sk-in-section","api_key_env":"  ","model":"gw-model"}}"#,
        );
        assert_eq!(
            stored_custom_provider(),
            CustomProvider {
                base_url: Some("https://gw.example/v1".into()),
                api_key: Some("sk-in-section".into()),
                api_key_env: None,
                model: Some("gw-model".into()),
            }
        );
        assert_eq!(Provider::Custom.base_url(), "https://gw.example/v1");
        assert_eq!(
            Provider::Custom.stored_key().as_deref(),
            Some("sk-in-section")
        );
        assert_eq!(Provider::Custom.saved_model().as_deref(), Some("gw-model"));

        // What the TUI saves wins: the key under api_keys, the last model picked.
        save_key("custom", "sk-from-tui").unwrap();
        save_model("custom", "picked-model").unwrap();
        assert_eq!(
            Provider::Custom.stored_key().as_deref(),
            Some("sk-from-tui")
        );
        assert_eq!(
            Provider::Custom.saved_model().as_deref(),
            Some("picked-model")
        );

        // Saving the base URL keeps the rest of the section and the file.
        save_custom_base_url(" http://localhost:4000/v1 ").unwrap();
        let custom = stored_custom_provider();
        assert_eq!(custom.base_url.as_deref(), Some("http://localhost:4000/v1"));
        assert_eq!(custom.model.as_deref(), Some("gw-model"));
        assert_eq!(custom.api_key.as_deref(), Some("sk-in-section"));
        assert_eq!(stored_theme().as_deref(), Some("nord"));

        // Other providers never read the custom section.
        assert_eq!(Provider::OpenAi.stored_key(), None);
        assert_eq!(Provider::Local.saved_model(), None);
    }

    /// The real on-disk writer must produce owner-only files, and must
    /// tighten a pre-existing looser file when rewriting it.
    #[cfg(unix)]
    #[test]
    fn config_file_is_written_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("orcacode-perm-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");

        write_private(&path, "{}\n").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "config must not be group/world readable");

        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "{}\n").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "rewrites tighten a loose pre-existing file");

        let _ = fs::remove_dir_all(&dir);
    }
}
