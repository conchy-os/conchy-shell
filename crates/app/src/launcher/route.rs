//! Which module owns the input, and what it searches for.

use super::page::ModuleMeta;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Index into the registry.
    pub module: usize,
    /// The input with the module's prefix removed.
    pub query: String,
}

impl Route {
    /// A prefilled external command starts at its own root. Only manual
    /// navigation away from the initial module adds a step back to it.
    pub fn can_return_to_launcher(&self, direct: bool, metas: &[ModuleMeta]) -> bool {
        !direct && self.module != route("", metas).module
    }
}

/// The longest matching prefix wins; a stray prefix character goes to help,
/// anything else to the default module.
pub fn route(input: &str, metas: &[ModuleMeta]) -> Route {
    let input = input.trim();
    let fallback = metas
        .iter()
        .position(|meta| meta.default)
        .or_else(|| help_index(metas))
        .unwrap_or(0);

    if input.is_empty() {
        return Route {
            module: fallback,
            query: String::new(),
        };
    }

    let best = metas
        .iter()
        .enumerate()
        .filter(|(_, meta)| !meta.prefix.is_empty() && input.starts_with(meta.prefix.as_ref()))
        .max_by_key(|(_, meta)| meta.prefix.len());
    if let Some((module, meta)) = best {
        return Route {
            module,
            query: input[meta.prefix.len()..].trim_start().to_string(),
        };
    }

    if (input == ";vpn" || input.starts_with(";vpn "))
        && let Some(module) = metas
            .iter()
            .position(|m| m.id == "vpnx" && m.prefix.as_ref() == ";vpnx")
    {
        return Route {
            module,
            query: input[4..].trim_start().to_owned(),
        };
    }
    let first = input.chars().next();
    let looks_like_prefix = metas.iter().any(|meta| meta.prefix.chars().next() == first);
    if looks_like_prefix && let Some(help) = help_index(metas) {
        return Route {
            module: help,
            query: input.to_string(),
        };
    }

    Route {
        module: fallback,
        query: input.to_string(),
    }
}

fn help_index(metas: &[ModuleMeta]) -> Option<usize> {
    metas.iter().position(|meta| meta.id == "help")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui::IconName;

    fn meta(id: &'static str, prefix: &'static str, default: bool) -> ModuleMeta {
        ModuleMeta {
            id,
            prefix: prefix.into(),
            name: id,
            icon: IconName::Layers,
            description: "",
            default,
            in_help: true,
        }
    }

    fn metas() -> Vec<ModuleMeta> {
        vec![
            meta("apps", "@", true),
            meta("services", ";s", false),
            meta("wallpaper", ";wp", false),
            meta("help", "?", false),
        ]
    }

    #[test]
    fn wireless_panels_route_from_default_and_custom_prefixes() {
        use crate::launcher::{config::ModulesConfig, modules};

        let mut config = ModulesConfig::default();
        for (wifi, bluetooth) in [(";wifi", ";blth"), (";net", ";bt")] {
            let metas: Vec<_> = modules::registry(&config)
                .into_iter()
                .map(|module| module.meta)
                .collect();
            for (prefix, id) in [(wifi, "wifi"), (bluetooth, "bluetooth")] {
                let selected = route(prefix, &metas);
                assert_eq!(metas[selected.module].id, id);
                assert!(metas[selected.module].in_help);
                assert!(selected.query.is_empty());
            }
            config.wifi.prefix = ";net".into();
            config.bluetooth.prefix = ";bt".into();
        }
    }

    #[test]
    fn only_a_module_entered_from_the_launcher_has_a_step_back() {
        let mut modules = metas();
        modules.push(meta("sysinfo", ";sys", false));
        for input in [";sys", ";sys firefox", ";wp"] {
            let selected = route(input, &modules);
            assert!(!selected.can_return_to_launcher(true, &modules));
            assert!(selected.can_return_to_launcher(false, &modules));
        }
        for input in ["", "firefox"] {
            assert!(!route(input, &modules).can_return_to_launcher(false, &modules));
        }
    }

    #[test]
    fn plain_text_goes_to_the_default_module() {
        assert_eq!(
            route("fire", &metas()),
            Route {
                module: 0,
                query: "fire".into()
            }
        );
    }

    #[test]
    fn short_vpn_command_respects_explicit_bindings() {
        let mut modules = metas();
        modules.push(meta("vpnx", ";vpnx", false));
        assert_eq!(
            route(";vpn Berlin", &modules),
            Route {
                module: 4,
                query: "Berlin".into()
            }
        );
        assert_eq!(route(";vpnx", &modules).module, 4);
        modules.push(meta("custom", ";vpn", false));
        assert_eq!(route(";vpn", &modules).module, 5);
    }

    #[test]
    fn longest_prefix_wins() {
        assert_eq!(
            route(";wp  forest", &metas()),
            Route {
                module: 2,
                query: "forest".into()
            }
        );
        assert_eq!(route(";s", &metas()).module, 1);
    }

    #[test]
    fn an_unknown_prefix_opens_help_with_the_whole_input() {
        assert_eq!(
            route(";x", &metas()),
            Route {
                module: 3,
                query: ";x".into()
            }
        );
    }

    #[test]
    fn empty_input_without_a_default_falls_back_to_help() {
        let metas: Vec<_> = metas().into_iter().filter(|m| !m.default).collect();
        assert_eq!(route("", &metas).module, 2);
    }
}
