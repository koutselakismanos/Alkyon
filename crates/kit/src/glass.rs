//! What the shell's panels are made of: a solid color, frosted glass blurred by the compositor, or
//! liquid glass, which also bends what is behind its edges. Hyprland only; niri's panels stay solid.
//! Liquid glass is drawn by HyprGlass (https://github.com/hyprnux/hyprglass), a Hyprland plugin that
//! install.sh builds. Without it, or while it is paused after a Hyprland update, panels are frosted.

use crate::palette::Rgb;
use std::path::PathBuf;

pub const KEY: &str = "panel_glass";
pub const LOOKS: [(&str, &str); 3] = [("solid", "Solid"), ("frosted", "Frosted"), ("liquid", "Liquid")];

/// The shell's surfaces that are glass. What fills the screen or sits over games stays solid.
const LAYERS: [&str; 12] = [
    "alkyon", "alkyon-notice", "alkyon-control", "alkyon-dock", "alkyon-dock-menu", "alkyon-menu", "alkyon-launcher", "alkyon-switcher", "alkyon-spaces", "alkyon-dictate", "alkyon-helper", "alkyon-layouts",
];

/// Fainter than this is no glass: above every shadow a panel casts, below the panels themselves.
const CUTOFF: f64 = 0.36;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Glass {
    #[default]
    Solid,
    Frosted,
    Liquid,
}

impl Glass {
    /// How much of the panel's own color lies over what shows through. Light glass takes more:
    /// dark ink on it needs a brighter ground.
    pub fn opacity(self, light: bool) -> f64 {
        match (self, light) {
            (Glass::Solid, _) => 1.0,
            (Glass::Frosted, false) => 0.64,
            (Glass::Frosted, true) => 0.74,
            (Glass::Liquid, false) => 0.46,
            (Glass::Liquid, true) => 0.62,
        }
    }

    /// A panel's color as glass. A little of the accent goes in: plain black or white over a
    /// blurred wallpaper turns to grey mud.
    pub fn stain(self, body: Rgb, accent: Rgb, light: bool) -> Rgb {
        match self {
            Glass::Solid => body,
            _ => accent.mix(body, if light { 0.05 } else { 0.10 }).alpha(self.opacity(light)),
        }
    }
}

/// The look picked in Settings.
pub fn chosen(t: &toml::Table) -> Glass {
    match crate::prefs::text(t, KEY, "frosted").as_str() {
        "solid" => Glass::Solid,
        "liquid" => Glass::Liquid,
        _ => Glass::Frosted,
    }
}

/// The look panels can have now.
pub fn now(t: &toml::Table) -> Glass {
    if crate::effects::reduced() || crate::wm::which() != crate::wm::Wm::Hyprland {
        return Glass::Solid;
    }
    match chosen(t) {
        Glass::Liquid if !running() => Glass::Frosted,
        look => look,
    }
}

/// Whether HyprGlass draws the panels in the Hyprland that runs now.
fn running() -> bool {
    crate::wm::hypr("j/hyprglass status").is_some_and(|s| drawing(&s))
}

fn drawing(status: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(status).is_ok_and(|s| s["features"]["layers"]["active"] == true && s["shaders"] != "failed")
}

/// The HyprGlass library, where install.sh or a package puts it.
pub fn plugin() -> Option<PathBuf> {
    ["/usr/local/lib/alkyon/hyprglass.so", "/usr/lib/alkyon/hyprglass.so", "/usr/lib/hyprglass/hyprglass.so"].into_iter().map(PathBuf::from).find(|p| p.is_file())
}

/// The panels' part of the Hyprland config. `windows`: windows are blurred too.
pub(crate) fn lua(look: Glass, windows: bool, light: bool, plugin: Option<&std::path::Path>) -> String {
    if look == Glass::Solid {
        return String::new();
    }
    let mut out = String::from("-- Settings > Appearance > Panels\n");
    if !windows {
        out.push_str("hl.window_rule({ name = \"alkyon-clear-windows\", match = { class = \".*\" }, no_blur = true })\n");
    }
    // HyprGlass takes this blur's place on the surfaces it draws.
    out.push_str(&format!("hl.layer_rule({{ name = \"alkyon-glass\", match = {{ namespace = \"^({})$\" }}, blur = true, ignore_alpha = {CUTOFF} }})\n", LAYERS.join("|")));
    let Some(plugin) = plugin.filter(|_| look == Glass::Liquid) else { return out };
    let theme = if light { "light" } else { "dark" };
    out.push_str(&format!(
        r#"hl.plugin.load({})
if hl.plugin.hyprglass then
    local hg = hl.plugin.hyprglass
    hg.config({{ enabled = false, default_theme = "{theme}", layers = {{ enabled = true, preset = "alkyon", mask_mode = "contour", mask_threshold = {CUTOFF} }} }})
    hg.preset("alkyon", {{
        blur_strength = 1.1, blur_iterations = 2, edge_height = 42, edge_thickness_px = 16, refraction_strength = 1.0, chromatic_aberration = 0.4,
        fresnel_strength = 0.4, fresnel_reflection = 0.6, specular_strength = 0.7, bevel_strength = 0.9, bevel_size = 1.5, bevel_tint = 0.1, lens_distortion = 0, tint_color = 0x00000000,
        dark = {{ brightness = 1.0, contrast = 1.05, saturation = 1.5, adaptive_dim = 0.17 }},
        light = {{ brightness = 1.05, contrast = 1.0, saturation = 1.4, adaptive_boost = 0.45 }},
    }})
    for _, name in ipairs({{ {} }}) do hg.layer(name) end
end
"#,
        crate::hyprconf::lua_str(&plugin.display().to_string()),
        LAYERS.map(|l| format!("\"{l}\"")).join(", "),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frosted_is_the_default_and_solid_writes_nothing() {
        assert_eq!(chosen(&toml::Table::new()), Glass::Frosted);
        assert_eq!(chosen(&"panel_glass = 'liquid'".parse().unwrap()), Glass::Liquid);
        assert!(lua(Glass::Solid, false, false, None).is_empty());
    }

    #[test]
    fn windows_stay_clear_unless_they_are_blurred_too() {
        assert!(lua(Glass::Frosted, false, false, None).contains("no_blur = true"));
        assert!(!lua(Glass::Frosted, true, false, None).contains("no_blur"));
    }

    #[test]
    fn liquid_loads_the_plugin_only_when_it_is_there() {
        let so = std::path::Path::new("/usr/local/lib/alkyon/hyprglass.so");
        assert!(!lua(Glass::Liquid, false, false, None).contains("plugin"));
        assert!(!lua(Glass::Frosted, false, false, Some(so)).contains("plugin"));
        let liquid = lua(Glass::Liquid, false, true, Some(so));
        // The blur rule stays, for when the plugin can't run.
        assert!(liquid.contains("ignore_alpha") && liquid.contains("default_theme = \"light\"") && liquid.contains("\"alkyon-dock\""));
    }

    #[test]
    fn panels_are_never_as_faint_as_their_shadows() {
        for look in [Glass::Frosted, Glass::Liquid] {
            for light in [false, true] {
                assert!(look.opacity(light) > CUTOFF + 0.05);
            }
        }
    }

    #[test]
    fn a_paused_plugin_is_not_drawing() {
        assert!(drawing(r#"{"shaders":"pending","features":{"layers":{"active":true}}}"#));
        assert!(!drawing(r#"{"shaders":"ready","features":{"layers":{"active":false,"reason":"hook_missing"}}}"#));
        assert!(!drawing("unknown request"));
    }
}
