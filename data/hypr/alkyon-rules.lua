-- Window and layer rules alkyon needs. Written by alkyon.
-- The desktop icons' surface is remapped to take keyboard focus; a fade would dim every icon.
-- The desktop clock hides while the lock screen's settles onto it (alkyon-unlock), and the two
-- swap with the same picture; a fade would dim the clock.
hl.layer_rule({ name = "alkyon-no-anim", match = { namespace = "^(alkyon|alkyon-wallpapers|alkyon-desktop|alkyon-desktop-icons|alkyon-unlock)$" }, no_anim = true })
-- Windows left out of screen sharing carry this tag: from the menu bar, its shortcut or
-- Settings > Window rules.
hl.window_rule({ name = "alkyon-hidden", match = { tag = "alkyon-hidden" }, no_screen_share = true })
hl.window_rule({ name = "alkyon-kitty-no-maximize", match = { class = "^kitty$" }, suppress_event = "maximize" })
