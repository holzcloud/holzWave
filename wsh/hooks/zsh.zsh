# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only

if [[ -n "${HOLZWAVE_IPC-}" && -z "${__holzwave_hook-}" ]]; then
  typeset -g __holzwave_hook=1
  typeset -g __holzwave_ran= __holzwave_cmd=
  __holzwave_preexec() {
    # A leading blank asks for the line not to be kept.
    if [[ $1 == ' '* ]]; then
      __holzwave_cmd=
    else
      __holzwave_cmd=$1
    fi
    __holzwave_ran=1
    builtin printf '\033]133;B\033\\\033]133;C\033\\'
  }
  __holzwave_precmd() {
    local s=$?
    if [[ -n "${__holzwave_ran-}" ]]; then
      __holzwave_ran=
      builtin printf '\033]133;D;%d\033\\' "$s"
    fi
    builtin printf '\033]133;A\033\\'
    if [[ -n "${__holzwave_cmd-}" ]]; then
      ({ builtin printf '%s\0' "$s" "$PWD" "$__holzwave_cmd" | wsh hist add --stdin; } >/dev/null 2>&1 &)
      __holzwave_cmd=
    fi
    return $s
  }
  autoload -Uz add-zsh-hook
  add-zsh-hook preexec __holzwave_preexec
  add-zsh-hook precmd __holzwave_precmd
fi
