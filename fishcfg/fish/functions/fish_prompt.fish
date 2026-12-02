# Carnation prompt: just the arrow
#   »   (dusty pink; bright red when the last command failed)
# Only adds user@host over SSH and "root" as root.
function fish_prompt
    set -l last_status $status

    if set -q SSH_TTY
        set_color a59e9c; echo -n (whoami)@(prompt_hostname)' '
    end
    if fish_is_root_user
        set_color -o ff6b6b; echo -n 'root '
    end

    if test $last_status -eq 0
        set_color -o d9a5a9
    else
        set_color -o ff6b6b
    end
    echo -n '» '
    set_color normal
end
