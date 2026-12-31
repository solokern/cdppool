#!/usr/bin/env bash
# Measures cdppool on benches/page, and other ways to take the same screenshot.
# Prints Markdown. Takes about a minute, needs no network. See benches/README.md.
#
#   benches/run.sh                      build a release binary and measure it
#   CDPPOOL=/path/to/cdppool ...        measure this one instead
#   CHROME=/path/to/chrome ...          this browser, for all of them
#   PLAYWRIGHT_CLI=/path/to/cli ...     also measure @playwright/cli
#   AGENT_BROWSER=/path/to/cli ...      also measure agent-browser
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."

if [ -z "${CDPPOOL-}" ]; then
    cargo build --release --locked --quiet
    CDPPOOL=$PWD/target/release/cdppool
fi
if [ -z "${CHROME-}" ]; then
    for CHROME in "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
        /usr/bin/google-chrome-stable /usr/bin/google-chrome /usr/bin/chromium; do
        [ ! -x "$CHROME" ] || break
    done
fi
repo=$PWD
help_with() { python3 -I "$repo/benches/helper.py" "$@"; }
version=$("$CHROME" --version)

# All tools get a home folder of their own, so that nothing of the user is read or left behind.
# The path is short because some of them put a socket there.
out=$(cd "$(mktemp -d /tmp/cdppool-bench.XXXXXX)" && pwd -P)
mkdir "$out/home" "$out/tmp"
cd "$out"
export HOME=$out/home TMPDIR=$out/tmp
unset XDG_CONFIG_HOME XDG_CACHE_HOME XDG_RUNTIME_DIR
python3 -I "$repo/benches/helper.py" serve "$repo/benches/page" > port &
server=$!
finish() {
    "$CDPPOOL" stop > /dev/null 2>&1 || true
    [ -z "${PLAYWRIGHT_CLI-}" ] || "$PLAYWRIGHT_CLI" close > /dev/null 2>&1 || true
    [ -z "${AGENT_BROWSER-}" ] || "$AGENT_BROWSER" close --all > /dev/null 2>&1 || true
    kill "$server" && wait "$server" 2> /dev/null || true
    rm -rf "$out"
}
trap finish EXIT
until [ -s port ]; do sleep 0.1; done
site=http://127.0.0.1:$(cat port)
url=$site/

# --- The ways to take a screenshot of 1280 x 800 at a scale of 2 ---

shot=$out/shot.png
pool_shot() { "$CDPPOOL" shot "$url" -o "$shot" --browser "$CHROME"; }
pool_audit() { "$CDPPOOL" audit "$url" --browser "$CHROME"; }
pool_stop() { "$CDPPOOL" stop; }

export AGENT_BROWSER_EXECUTABLE_PATH=$CHROME
agent_cold() { "$AGENT_BROWSER" batch 'set viewport 1280 800 2' "open $url" "screenshot $shot"; }
agent_shot() { "$AGENT_BROWSER" batch "open $url" "screenshot $shot"; }
agent_stop() { "$AGENT_BROWSER" close; }

mkdir .playwright
printf '{"browser":{"contextOptions":{"viewport":{"width":1280,"height":800},"deviceScaleFactor":2},"launchOptions":{"executablePath":"%s"}}}\n' \
    "$CHROME" > .playwright/cli.config.json
playwright_cold() { "$PLAYWRIGHT_CLI" open "$url" && "$PLAYWRIGHT_CLI" screenshot --hires --filename="$shot"; }
playwright_shot() { "$PLAYWRIGHT_CLI" goto "$url" && "$PLAYWRIGHT_CLI" screenshot --hires --filename="$shot"; }
playwright_stop() { "$PLAYWRIGHT_CLI" close; }

# Without the two flags about passwords, it waits for the keychain forever. The alarm ends it if it hangs.
chrome_shot() {
    perl -e 'alarm 30; exec @ARGV' "$CHROME" --headless --screenshot="$shot" --window-size=1280,800 \
        --force-device-scale-factor=2 --hide-scrollbars --user-data-dir="$out/tmp/profile-$RANDOM" --no-first-run \
        --use-mock-keychain --password-store=basic "$url"
}

# --- Measuring ---

TIMEFORMAT=%R
median() { sort -n | awk '{ v[NR] = $1 } END { printf "%d", 1000 * (v[int((NR + 1) / 2)] + v[int(NR / 2) + 1]) / 2 }'; }
# The median time in ms of $1 runs of $2, each after a run of $3 that is not counted.
timed() {
    local i
    for ((i = 0; i < $1; i++)); do
        "${3-:}" > /dev/null 2>&1
        { time "$2" > "$out/last.log" 2>&1; } 2>&1 || { cat "$out/last.log" >&2 && return 1; }
    done | median
}

# Memory in KB of every process, without counting what processes share more than once.
footprints() {
    case $(uname) in
    Darwin) top -l 1 -stats pid,mem | awk '$1 ~ /^[0-9]+\*?$/ && NF == 2 {
        n = $2 + 0; if ($2 ~ /M/) n *= 1024; if ($2 ~ /G/) n *= 1048576; if ($2 ~ /[0-9]B/) n = 0; print $1 + 0, n }' ;;
    *) grep -H '^Pss:' /proc/[0-9]*/smaps_rollup 2> /dev/null | awk -F '[/: ]+' '{ print $3, $6 }' ;;
    esac
}
# MB and number of all processes that know this folder, and of what they started.
memory() {
    { footprints && echo && ps -axo pid=,ppid=,command=; } | out=$out awk -v self=$$ -v server="$server" '
        NF == 0 { tree = 1; next }
        !tree { size[$1] = $2; next }
        { parent[$1] = $2; if (index($0, ENVIRON["out"])) mine[$1] = 1 }
        END {
            for (pid in parent) {
                for (p = pid; p > 1 && !(p in mine) && p != self; p = parent[p]) {}
                if (p in mine && p != self && pid != server) { sum += size[pid]; n++ }
            }
            printf "%d %d\n", sum / 1024, n
        }'
}
# The largest of these, sampled during ten more runs of $1.
peak() {
    local i
    for ((i = 0; i < 10; i++)); do "$1" > /dev/null 2>&1; done &
    local work=$!
    while kill -0 $work 2> /dev/null; do memory; done | sort -n | tail -1 | awk '{ printf "%d MB, %d processes", $1, $2 }'
}

row() { printf '| %s | %s | %s | %s | %s | %s |\n' "$@"; }
# A row for the tool $1, with the functions $2_cold, $2_shot and $2_stop, and $3 warm runs. A tool that
# leaves nothing running has none, and is gone before its memory could be sampled.
measure() {
    local cold warm='always cold' memory='not measured' probe
    cold=$(timed 5 "${2}_cold" "${2}_stop")
    if [ "$3" -gt 0 ]; then
        warm=$(timed "$3" "${2}_shot")
        memory=$(peak "${2}_shot")
    fi
    # A picture of another size would not be a fair comparison.
    [ "$(help_with size "$shot")" = '2560 1600' ] || { echo "$1: not 2560 x 1600" >&2 && return 1; }
    probe=$(url=$site/probe.html && "${2}_shot" > /dev/null 2>&1 && "${2}_shot" > /dev/null 2>&1 && help_with probe "$shot")
    row "$1" "$cold" "$warm" "$memory" "${probe%% *}" "${probe#* }"
    "${2}_stop" > /dev/null 2>&1
}

row Tool 'Cold, ms' 'Warm, ms' 'Peak memory' 'Cookies and storage' 'Data that comes later'
row --- ---: ---: ---: --- ---
pool_cold() { pool_shot; }
measure "\`cdppool shot\`" pool 20
cold=$(timed 5 pool_audit pool_stop)
warm=$(timed 20 pool_audit)
row "\`cdppool audit\`" "$cold" "$warm" "$(peak pool_audit)" clean waits
pool_stop > /dev/null
left=$(memory)
version_of() { "$1" --version | awk '{ print $NF }'; }
[ -z "${AGENT_BROWSER-}" ] || measure "\`agent-browser\` $(version_of "$AGENT_BROWSER")" agent 20
[ -z "${PLAYWRIGHT_CLI-}" ] || measure "\`@playwright/cli\` $(version_of "$PLAYWRIGHT_CLI")" playwright 10
chrome_cold() { chrome_shot; }
chrome_stop() { :; }
measure "\`chrome --headless --screenshot\`" chrome 0

echo
echo "- After \`cdppool stop\`: ${left#* } processes left"
echo "- Binary: $(wc -c < "$CDPPOOL" | tr -d ' ') bytes, $("$CDPPOOL" --version), $(uname -sm), $version"
