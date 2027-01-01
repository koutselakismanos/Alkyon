-- Shake the mouse to find the pointer (Settings > Mouse). Hyprland doesn't say when the
-- pointer moves, so its place is read often: three quick turns back and forth make it large.
do
    local every, swing, back = 30, 80, 24 -- ms between reads; px across; px back that is a turn
    local recent, calm = 20, 18          -- reads a turn counts for; reads of quiet before shrinking
    local theme = @theme@
    local size = @size@
    local tick, last, big = 0, 0, false
    local axes = { x = { turns = {} }, y = { turns = {} } }

    local function set(px)
        hl.exec_cmd("hyprctl setcursor '" .. theme:gsub("'", "'\\''") .. "' " .. px)
    end

    -- Whether this read completes a shake along one way.
    local function read(a, p)
        if not a.far then
            a.from, a.far, a.dir = p, p, 0
        end
        if a.dir == 0 then
            if math.abs(p - a.from) > back then
                a.dir, a.far = p > a.from and 1 or -1, p
            end
        elseif (p - a.far) * a.dir > 0 then
            a.far = p
        elseif (a.far - p) * a.dir > back then
            if math.abs(a.far - a.from) >= swing then
                a.turns[#a.turns + 1] = tick
            else
                a.turns = {}
            end
            a.from, a.far, a.dir = a.far, p, -a.dir
        end
        while a.turns[1] and tick - a.turns[1] > recent do
            table.remove(a.turns, 1)
        end
        return #a.turns >= 3
    end

    hl.timer(function()
        tick = tick + 1
        local p = hl.get_cursor_pos()
        if not p then
            return
        end
        local x, y = read(axes.x, p.x), read(axes.y, p.y)
        if x or y then
            last = tick
            if not big then
                -- A full-screen game turns back and forth on purpose.
                local w = hl.get_active_window()
                if not (w and (w.fullscreen == true or w.fullscreen == 2)) then
                    big = true
                    set(math.min(size * 4, 128))
                end
            end
        elseif big and tick - last > calm then
            big = false
            set(size)
        end
    end, { timeout = every, type = "repeat" })
end
