# Right side: exit code if non-zero, duration if > 2s, then the time
function fish_right_prompt
    set -l st $status
    if test $st -ne 0
        set_color ff6b6b; echo -n "× $st  "
    end
    if test -n "$CMD_DURATION"; and test $CMD_DURATION -gt 2000
        set -l s (math --scale=1 $CMD_DURATION / 1000)
        if test $CMD_DURATION -ge 60000
            set s (math -s0 $CMD_DURATION / 60000)m(math -s0 $CMD_DURATION % 60000 / 1000)s
        else
            set s $s"s"
        end
        set_color d9b38c; echo -n "$s  "
    end
    set_color 4f4848; echo -n (date +%H:%M)
    set_color normal
end
