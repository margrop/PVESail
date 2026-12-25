#!/bin/sh
set -eu
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH
cache="/var/lib/pvesail/overview-baseline-cache"
mkdir -p "$(dirname "$cache")"
mkdir -p -m 0700 /run/pvesail
lock="/run/pvesail/overview-baseline-cache.lock"
exec 9>"$lock"
flock -n 9 || exit 0
old="$(mktemp "${cache}.old.XXXXXX")"
sample_tmp=""
tmp=""
trap 'rm -f "$old" "$tmp" "$sample_tmp"' EXIT
[ -r "$cache" ] && cp "$cache" "$old" || : > "$old"

old_num() {
    key="$1"
    awk -F': ' -v key="$key" '$1 == key { print $2; exit }' "$old" | awk '{ print $1 }'
}

max_num() {
    a="$1"
    b="$2"
    awk -v a="$a" -v b="$b" 'BEGIN {
        if (a == "" && b == "") exit
        if (a == "") { print b; exit }
        if (b == "") { print a; exit }
        print (a + 0 >= b + 0 ? a : b)
    }'
}

read_first_number() {
    for f in "$@"; do
        [ -r "$f" ] || continue
        v="$(cat "$f" 2>/dev/null || true)"
        case "$v" in ""|*[!0-9]*) continue ;; esac
        [ "$v" -gt 0 ] && { printf '%s\n' "$v"; return 0; }
    done
    return 1
}

sample_once() {
    sample_tmp="$(mktemp /run/pvesail/baseline-sample.XXXXXX)"
    {
        for d in /sys/devices/system/cpu/cpu[0-9]*; do
            [ -d "$d" ] || continue
            cpu="${d##*/cpu}"
            cur_khz="$(read_first_number "$d/cpufreq/scaling_cur_freq" "$d/cpufreq/cpuinfo_cur_freq" 2>/dev/null || true)"
            max_khz="$(read_first_number "$d/cpufreq/cpuinfo_max_freq" "$d/cpufreq/scaling_max_freq" 2>/dev/null || true)"
            best_khz="$(max_num "$cur_khz" "$max_khz")"
            [ -n "$best_khz" ] || continue
            new_mhz="$(awk -v khz="$best_khz" 'BEGIN { printf "%.3f", khz / 1000 }')"
            key="pvesail_cpu${cpu}_baseline_max_mhz"
            old_mhz="$(old_num "$key")"
            best_mhz="$(max_num "$old_mhz" "$new_mhz")"
            [ -n "$best_mhz" ] && printf "%s: %.3f MHz\n" "$key" "$best_mhz"
        done
        for f in /sys/class/hwmon/hwmon*/fan*_input; do
            [ -r "$f" ] || continue
            rpm="$(cat "$f" 2>/dev/null || true)"
            case "$rpm" in ""|*[!0-9]*) continue ;; esac
            [ "$rpm" -gt 0 ] || continue
            label_file="$(dirname "$f")/$(basename "$f" _input)_label"
            if [ -r "$label_file" ]; then
                label="$(tr '\r\n:' '   ' < "$label_file" 2>/dev/null | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' || true)"
            else
                label="$(basename "$f" _input)"
            fi
            [ -n "$label" ] || label="$(basename "$f" _input)"
            max_file="$(dirname "$f")/$(basename "$f" _input)_max"
            max_rpm=""
            if [ -r "$max_file" ]; then
                max_rpm="$(cat "$max_file" 2>/dev/null || true)"
                case "$max_rpm" in ""|*[!0-9]*) max_rpm="" ;; esac
            fi
            best_rpm="$(max_num "$rpm" "$max_rpm")"
            key="pvesail_fan_baseline_max:${label}"
            old_rpm="$(old_num "$key")"
            best_rpm="$(max_num "$old_rpm" "$best_rpm")"
            [ -n "$best_rpm" ] && printf "%s: %.0f RPM\n" "$key" "$best_rpm"
        done
    } > "$sample_tmp"
    if [ -s "$sample_tmp" ]; then
        tmp="$(mktemp "${cache}.tmp.XXXXXX")"
        sort -u "$old" "$sample_tmp" | awk -F': ' '
            function num(v) { sub(/ .*/, "", v); return v + 0 }
            $1 != "" {
                if (!seen[$1] || num($2) > num(value[$1])) {
                    seen[$1] = 1
                    value[$1] = $2
                }
            }
            END {
                for (key in value) print key ": " value[key]
            }
        ' | sort > "$tmp"
        chmod 0644 "$tmp"
        mv "$tmp" "$cache"
        tmp=""
        cp "$cache" "$old"
    fi
    rm -f "$sample_tmp"
    sample_tmp=""
}

boot_uptime="$(awk '{ print int($1) }' /proc/uptime 2>/dev/null || echo 999999)"
if [ "$boot_uptime" -lt 600 ]; then
    while :; do
        sample_once
        boot_uptime="$(awk '{ print int($1) }' /proc/uptime 2>/dev/null || echo 999999)"
        [ "$boot_uptime" -ge 600 ] && break
        sleep 15
    done
else
    sample_once
fi
rm -f "$old" "$tmp"
