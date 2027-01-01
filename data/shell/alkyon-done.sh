# Alkyon: tells the desktop when a command that took a while ends, in bash and zsh.
# It stays quiet while you are looking at that terminal. Off: export ALKYON_DONE=off
if [ -n "${BASH_VERSION-}${ZSH_VERSION-}" ] && [ "${ALKYON_DONE-}" != off ]; then
case $- in *i*)
    _alkyon_report() {  # status, seconds, command
        [ "$2" -ge 30 ] && command -v alkyonctl >/dev/null 2>&1 || return 0
        (alkyonctl msg done "$1" "$2" "$$" "$3" >/dev/null 2>&1 &)
    }
    if [ -n "${ZSH_VERSION-}" ]; then
        _alkyon_preexec() { _alkyon_at=$SECONDS _alkyon_cmd=$1; }
        _alkyon_precmd() {
            local s=$?
            [ -n "${_alkyon_at-}" ] && _alkyon_report "$s" "$((SECONDS - _alkyon_at))" "$_alkyon_cmd"
            unset _alkyon_at
        }
        autoload -Uz add-zsh-hook && add-zsh-hook preexec _alkyon_preexec && add-zsh-hook precmd _alkyon_precmd
    elif [ -z "${_alkyon_hooked-}" ]; then
        _alkyon_hooked=1
        _alkyon_none=_  # Bash skips the sum inside an unset variable.
        # PS0 is read just before a command runs; the empty substring keeps it silent.
        PS0="${PS0-}"'${_alkyon_none:$((_alkyon_at=SECONDS,0)):0}'
        _alkyon_prompt() {
            local s=$?
            if [ -n "${_alkyon_at-}" ]; then
                _alkyon_report "$s" "$((SECONDS - _alkyon_at))" "$(HISTTIMEFORMAT= builtin history 1 | sed 's/^ *[0-9]*[* ] *//')"
                unset _alkyon_at
            fi
            return $s
        }
        case "$(declare -p PROMPT_COMMAND 2>/dev/null)" in
            "declare -a"*) PROMPT_COMMAND=(_alkyon_prompt "${PROMPT_COMMAND[@]}") ;;
            *) PROMPT_COMMAND="_alkyon_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;;
        esac
    fi
;; esac
fi
