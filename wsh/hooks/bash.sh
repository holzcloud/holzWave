# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only

if [ -n "${HOLZWAVE_IPC-}" ] && [ -z "${__holzwave_hook-}" ]; then
  __holzwave_hook=1
  __holzwave_ran=
  __holzwave_hist() {
    local s=$? c
    # The entry with its number, so that a new line is told apart from the one before even when the text is the same.
    c=$(HISTTIMEFORMAT= builtin history 1)
    if [ -z "${__holzwave_last+set}" ]; then
      # The first prompt: what is last in the history then was typed before this shell.
      __holzwave_last=$c
    elif [ -n "$c" ] && [ "$c" != "$__holzwave_last" ]; then
      __holzwave_last=$c
      c=$(builtin printf '%s\n' "$c" | sed 's/^ *[0-9]*[* ] //')
      case $c in
        ''|' '*) ;;
        *) ({ builtin printf '%s\0' "$s" "$PWD" "$c" | wsh hist add --stdin; } >/dev/null 2>&1 &) ;;
      esac
    fi
    return $s
  }
  if [ "${BASH_VERSINFO[0]:-0}" -gt 4 ] || { [ "${BASH_VERSINFO[0]:-0}" -eq 4 ] && [ "${BASH_VERSINFO[1]:-0}" -ge 4 ]; }; then
    if shopt -q promptvars; then
      __holzwave_marks() {
        local s=$?
        if [ -n "${__holzwave_ran-}" ]; then
          __holzwave_ran=
          builtin printf '\033]133;D;%d\033\\' "$s"
        fi
        builtin printf '\033]133;A\033\\'
        return $s
      }
      PS0="${PS0-}"'${__holzwave_ran[$((__holzwave_ran=1))]-}\033]133;B\033\\\033]133;C\033\\'
      PROMPT_COMMAND="__holzwave_marks;__holzwave_hist${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
    else
      PROMPT_COMMAND="__holzwave_hist${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
    fi
  else
    PROMPT_COMMAND="__holzwave_hist${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
  fi
fi
