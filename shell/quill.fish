# Loaded by fish when it runs inside Quill. Nothing here touches your own config.
if status is-interactive; and set -q QUILL_INTEGRATION
    set -l options (string split , -- $QUILL_INTEGRATION)
    set -e QUILL_INTEGRATION

    # Hide our folder from the programs you run.
    if set -q QUILL_DATA_DIR
        set -l kept
        for dir in (string split : -- "$XDG_DATA_DIRS")
            test "$dir" != "$QUILL_DATA_DIR"; and set -a kept $dir
        end
        set -gx XDG_DATA_DIRS (string join : -- $kept)
        if set -q QUILL_NO_XDG
            set -e XDG_DATA_DIRS
        end
        set -e QUILL_DATA_DIR
        set -e QUILL_NO_XDG
    end

    # Quill rearranges text itself when the window is resized, like the terminals fish knows by name.
    # If fish redrew its prompt as well, the two would fight and leave old prompts behind.
    if not set -q fish_handle_reflow
        set -g fish_handle_reflow 0
    end

    if contains -- no-greeting $options
        function fish_greeting
        end
    end

    if contains -- no-prompt $options
        # Runs just before the first prompt, after config.fish has had its say.
        function __quill_prompt --on-event fish_prompt
            functions -e __quill_prompt
            function fish_prompt
            end
            function fish_right_prompt
            end
            function fish_mode_prompt
            end
        end
    end
end
