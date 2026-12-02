cd "$(dirname "$0")"; DISPLAY=:0 Xephyr :7 -screen 1600x900 -ac >/dev/null 2>&1 & XP=$!
sleep 2; export DISPLAY=:7; unset WAYLAND_DISPLAY; export XDG_STATE_HOME=$PWD/state XDG_DATA_HOME=$PWD/data XDG_CONFIG_HOME=$PWD/config
mkdir -p config/quill; cp -r fishcfg/fish config/; rm -rf data/fish config/fish/fish_variables
printf 'check_for_updates = false\nopening = false\nprompt = "My shell'"'"'s"\ngreeting = false\nshell = "fish"\ncursor_flash = "Off"\n' > config/quill/config.toml
mkdir -p state/quill; echo "main 0 0 1400 800 0" > state/quill/windows
for b in "$@"; do $b 2>>err & P=$!; sleep 2.5
 ./xt type "seq 1 12; echo \$fish_handle_reflow" 2>/dev/null || true
 ./ty 'seq 1 12; echo $fish_handle_reflow'; sleep 1; ./xt ${b##*/}_a 1 1
 ./rs 25; sleep 1.5; ./xt ${b##*/}_b 1 1; kill $P; wait $P 2>/dev/null; done
kill $XP; cat err; : > err
