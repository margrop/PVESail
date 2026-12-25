#!/bin/sh
set -eu
PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
export PATH
cache="/var/lib/pvesail/disk-smart-cache"
mkdir -p "$(dirname "$cache")"
mkdir -p -m 0700 /run/pvesail
lock="/run/pvesail/disk-smart-cache.lock"
exec 9>"$lock"
flock -n 9 || exit 0
tmp="$(mktemp "${cache}.tmp.XXXXXX")"
trap 'rm -f "$tmp"' EXIT

{
    if command -v lsblk >/dev/null 2>&1; then
        lsblk -bdn -o NAME,TYPE,SIZE 2>/dev/null | awk '$2 == "disk" && $3 > 0 { print $1 }' | sort | while IFS= read -r name; do
            case "$name" in ""|loop*|ram*|zram*|nbd*|fd*|sr*|dm-*|md*|zd*|rbd*|drbd*) continue ;; esac
            dev="/dev/$name"
            [ -b "$dev" ] || continue
            case "$name" in
                nvme*n*) kind="NVME" ;;
                sd*) kind="SATA" ;;
                vd*) kind="VirtIO" ;;
                xvd*) kind="Xen" ;;
                *) kind="Disk" ;;
            esac
            seq="$(cat "/sys/block/$name/diskseq" 2>/dev/null || true)"
            boot="$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || true)"
            stamp="$(cut -d. -f1 /proc/uptime 2>/dev/null || true)"
            printf "PVESAIL_DISK_BEGIN\n"
            printf "Cache-Sample: %s %s %s\n" "$boot" "$seq" "$stamp"
            printf "Device: %s\n" "$dev"
            printf "Type: %s\n" "$kind"
            model=""
            [ -r "/sys/block/${name}/device/model" ] && model="$(cat "/sys/block/${name}/device/model" 2>/dev/null | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
            [ -n "$model" ] || model="$(lsblk -dn -o MODEL "$dev" 2>/dev/null | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')"
            [ -n "$model" ] && printf "Model Number: %s\n" "$model"
            if command -v blockdev >/dev/null 2>&1; then
                bytes="$(blockdev --getsize64 "$dev" 2>/dev/null || true)"
                case "$bytes" in
                    ''|*[!0-9]*) ;;
                    *) awk -v b="$bytes" 'BEGIN { printf "Namespace 1 Size/Capacity: [%.2f GB]\n", b/1000000000 }' ;;
                esac
            fi
            if [ "$kind" = "NVME" ] && command -v nvme >/dev/null 2>&1; then
                timeout 10s nvme smart-log "$dev" 2>/dev/null | awk -F: '
                    function trim(v) { gsub(/^[ \t]+|[ \t]+$/, "", v); return v }
                    function key_name(v) { v=tolower(trim(v)); gsub(/[ \t]+/, "_", v); return v }
                    function pct(v) { v=trim(v); sub(/%/, "", v); return v "%" }
                    function temp_c(v, first) {
                        v=trim(v)
                        first=v
                        sub(/ .*/, "", first)
                        if (first ~ /^[0-9]+$/ && v ~ /F/) {
                            return int((first - 32) * 5 / 9 + 0.5)
                        }
                        return first
                    }
                    function data_units(v) {
                        raw=trim(v)
                        count=raw
                        sub(/[ \t(].*/, "", count)
                        display=raw
                        if (display ~ /\(/) {
                            sub(/^[^(]*\(/, "[", display)
                            sub(/\).*/, "]", display)
                            return count " " display
                        }
                        return "[" count "]"
                    }
                    {
                        key=key_name($1)
                        value=trim($2)
                        if (key == "critical_warning") print "Critical Warning: " value
                        if (key == "temperature") print "Temperature: " temp_c(value)
                        if (key == "available_spare" || key == "avail_spare") print "Available Spare: " pct(value)
                        if (key == "available_spare_threshold" || key == "spare_thresh") print "Available Spare Threshold: " pct(value)
                        if (key == "percentage_used") { sub(/%/, "", value); print "Percentage Used: " value }
                        if (key == "data_units_read") print "Data Units Read: " data_units(value)
                        if (key == "data_units_written") print "Data Units Written: " data_units(value)
                        if (key == "power_cycles") print "Power Cycles: " value
                        if (key == "power_on_hours") print "Power On Hours: " value
                        if (key == "unsafe_shutdowns") print "Unsafe Shutdowns: " value
                        if (key == "media_errors") print "Media and Data Integrity Errors: " value
                        if (key == "num_err_log_entries") print "Error Information Log Entries: " value
                    }
                '
            fi
            if command -v smartctl >/dev/null 2>&1; then
                timeout 10s smartctl -n standby -H -A -i "$dev" 2>/dev/null | awk '
                    function trim(v) { gsub(/^[ \t]+|[ \t]+$/, "", v); return v }
                    function after_colon(v) { sub(/^[^:]*:/, "", v); return trim(v) }
                    /^[ \t]*Device Model:/ { print "Model Number: " after_colon($0) }
                    /^[ \t]*Model Number:/ { print "Model Number: " after_colon($0) }
                    /^[ \t]*User Capacity:/ { v=after_colon($0); if (match(v, /\[[^]]+\]/)) print "Namespace 1 Size/Capacity: " substr(v, RSTART, RLENGTH) }
                    /^[ \t]*SMART overall-health self-assessment test result:/ { print "Health: " after_colon($0) }
                    /^[ \t]*SMART Health Status:/ { print "Health: " after_colon($0) }
                    /^[ \t]*Critical Warning:/ { print "Critical Warning: " after_colon($0) }
                    /^[ \t]*Temperature:/ { v=after_colon($0); sub(/ .*/, "", v); print "Temperature: " v }
                    /^[ \t]*Available Spare:/ { print "Available Spare: " after_colon($0) }
                    /^[ \t]*Available Spare Threshold:/ { print "Available Spare Threshold: " after_colon($0) }
                    /^[ \t]*Percentage Used:/ { v=after_colon($0); sub(/%/, "", v); print "Percentage Used: " v }
                    /^[ \t]*Data Units Read:/ { print "Data Units Read: " after_colon($0) }
                    /^[ \t]*Data Units Written:/ { print "Data Units Written: " after_colon($0) }
                    /^[ \t]*Power Cycles:/ { print "Power Cycles: " after_colon($0) }
                    /^[ \t]*Power On Hours:/ { print "Power On Hours: " after_colon($0) }
                    /^[ \t]*Unsafe Shutdowns:/ { print "Unsafe Shutdowns: " after_colon($0) }
                    /^[ \t]*Media and Data Integrity Errors:/ { print "Media and Data Integrity Errors: " after_colon($0) }
                    /^[ \t]*Error Information Log Entries:/ { print "Error Information Log Entries: " after_colon($0) }
                    {
                        line=$0
                        gsub(/^[ \t]+|[ \t]+$/, "", line)
                        n=split(line, col, /[ \t]+/)
                        attr=col[2]
                        raw=col[n]
                        if (attr == "Temperature_Celsius" || attr == "Airflow_Temperature_Cel") print "Temperature: " raw
                        if (attr == "Power_On_Hours") print "Power On Hours: " raw
                        if (attr == "Power_Cycle_Count") print "Power Cycles: " raw
                        if (attr == "Unsafe_Shutdown_Count") print "Unsafe Shutdowns: " raw
                        if (attr == "Reallocated_Sector_Ct") print "Reallocated Sectors: " raw
                        if (attr == "Current_Pending_Sector") print "Pending Sectors: " raw
                        if (attr == "Offline_Uncorrectable") print "Uncorrectable Sectors: " raw
                        if (attr == "UDMA_CRC_Error_Count") print "CRC Errors: " raw
                    }
                '
            fi
            printf "PVESAIL_DISK_END\n"
        done
    fi
} > "$tmp"

if [ -s "$tmp" ]; then
    chmod 0644 "$tmp"
    mv "$tmp" "$cache"
fi
