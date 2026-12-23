//! Built-in launcher modules. Adding one means a directory here and a line in
//! [`registry`].

pub mod apps;
pub mod calculator;
pub mod calendar;
pub mod clipboard;
pub mod config;
pub mod connectivity;
pub mod equalizer;
pub mod help;
pub mod kernel;
pub mod keys;
pub mod mic;
pub mod mpris;
pub mod packages;
pub mod power;
pub mod projection;
pub mod services;
pub mod shell;
pub mod snapshots;
pub mod sysinfo;
pub mod theme;
pub mod vpnx;
pub mod wallpaper;
pub mod web;

use super::config::ModulesConfig;
use super::page::ModuleDescriptor;

/// Every module, in help and footer order. Help comes last so it can list the
/// rest.
pub fn registry(config: &ModulesConfig) -> Vec<ModuleDescriptor> {
    let mut modules = vec![
        apps::descriptor(&config.apps),
        shell::descriptor(&config.shell),
        web::descriptor(&config.web),
        wallpaper::descriptor(&config.wallpaper),
        theme::descriptor(&config.themes),
        services::descriptor(&config.services),
        power::descriptor(&config.power),
        projection::descriptor(&config.projection, config.config.prefix.clone()),
        sysinfo::descriptor(&config.sysinfo),
        mpris::descriptor(&config.mpris),
        equalizer::descriptor(&config.equalizer),
        mic::descriptor(&config.mic),
        calculator::descriptor(&config.calculator),
        calendar::descriptor(&config.calendar),
        clipboard::descriptor(&config.clipboard),
        snapshots::descriptor(&config.snapshots),
        packages::descriptor(&config.packages),
        kernel::descriptor(&config.kernel),
        keys::descriptor(&config.keys),
        vpnx::descriptor(&config.vpnx),
        connectivity::wifi_descriptor(&config.wifi),
        connectivity::bluetooth_descriptor(&config.bluetooth),
        config::descriptor(&config.config),
    ];
    let listed = modules.iter().map(|module| module.meta.clone()).collect();
    modules.push(help::descriptor(&config.help, listed));
    modules
}
