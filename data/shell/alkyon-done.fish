# Alkyon: tells the desktop when a command that took a while ends.
# It stays quiet while you are looking at that terminal. Off: set -gx ALKYON_DONE off
if status is-interactive; and test "$ALKYON_DONE" != off
    function _alkyon_done --on-event fish_postexec
        set -l s $status
        set -l seconds (math -s0 "$CMD_DURATION / 1000")
        test $seconds -ge 30; and command -q alkyonctl; or return
        alkyonctl msg done $s $seconds $fish_pid "$argv[1]" >/dev/null 2>&1 &
    end
end
