# Loaded by bash when it runs inside Quill. Nothing here touches your own config.
[ -f ~/.bashrc ] && . ~/.bashrc

case ",$QUILL_INTEGRATION," in
*,no-prompt,*)
    __quill_prompt() { PS1=; }
    # Runs after whatever else sets the prompt.
    if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND+=(__quill_prompt)
    else
        PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND$'\n'}__quill_prompt"
    fi
    ;;
esac

if [ -n "$QUILL_NO_XDG" ]; then
    unset XDG_DATA_DIRS
elif [ -n "$QUILL_DATA_DIR" ]; then
    XDG_DATA_DIRS=${XDG_DATA_DIRS#"$QUILL_DATA_DIR:"}
fi
unset QUILL_INTEGRATION QUILL_DATA_DIR QUILL_NO_XDG
