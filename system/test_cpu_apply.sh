#!/bin/sh
# cheip-helper's power saving on a made-up phone: two groups of cores, no top
# speed ever chosen in Settings, a boost switch that refuses every value and
# Wi-Fi that answers with an error.
# usage: sh system/test_cpu_apply.sh [helper]
set -eu
H=${1:-$(dirname "$0")/cheip-helper}
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
C=$T/sys/devices/system/cpu; G=$T/sys/class/devfreq/1.gpu
mkdir -p "$T/lib" "$T/run" "$T/log" "$T/bin" "$C/cpufreq/boost" "$G" "$T/sys/class/net/wlan0/wireless"
for c in 0 1 2 3; do mkdir -p "$C/cpu$c"; echo 1 > "$C/cpu$c/online"; done
echo "0 1" > "$T/slow"; echo "2 3" > "$T/fast"
group() { # name, cores, steps
	P=$C/cpufreq/$1; mkdir -p "$P"; cp "$T/$2" "$P/related_cpus"; echo "$3" > "$P/scaling_available_frequencies"
	echo "${3##* }" | tee "$P/cpuinfo_max_freq" > "$P/scaling_max_freq"; echo 300000 > "$P/scaling_min_freq"
}
group policy0 slow "300000 500000 1000000"; group policy2 fast "300000 1000000 2000000"
for c in 0 1; do ln -s ../cpufreq/policy0 "$C/cpu$c/cpufreq"; done; for c in 2 3; do ln -s ../cpufreq/policy2 "$C/cpu$c/cpufreq"; done
echo gpu > "$G/name"; echo "100 200 300" > "$G/available_frequencies"; echo 300 > "$G/max_freq"
echo off > "$T/wifi"; printf '#!/bin/sh\ncase "$3" in get) echo "Power save: $(cat %s/wifi)" ;; set) echo "$5" > %s/wifi; exit 1 ;; esac\n' "$T" "$T" > "$T/bin/iw"; chmod 755 "$T/bin/iw"
sed -e "s#/var/lib/cheip#$T/lib#g; s#/run/cheip#$T/run/cheip#g; s#/var/log/#$T/log/#g; s#:-/sys}#:-$T/sys}#g; s#/sys/#$T/sys/#g" "$H" > "$T/helper"; chmod 755 "$T/helper"
is() { # what happens, the state it must end in: cores on, slow top, fast top, lowest speed, graphics top, Wi-Fi saving
	what=$1; want=$2; shift 2; PATH="$T/bin:$PATH" "$T/helper" "$@" 2> /dev/null || true
	got="$(cat "$C"/cpu?/online | tr -d '\n') $(cat "$C/cpufreq/policy0/scaling_max_freq") $(cat "$C/cpufreq/policy2/scaling_max_freq") $(cat "$C/cpufreq/policy0/scaling_min_freq") $(cat "$G/max_freq") $(cat "$T/wifi")"
	[ "$got" = "$want" ] || { echo "FAILED $what: $got, not $want"; exit 1; }; echo "ok: $what"
}
is "start" "1111 1000000 2000000 787200 300 off" cpu-apply
is "screen off, cores that never sleep" "1100 500000 1000000 300000 100 on" ui off
mv "$C/cpufreq/policy2/cpuinfo_max_freq" "$T/kept"; mkdir "$C/cpufreq/policy2/cpuinfo_max_freq"  # a group that is off cannot be read
is "the same again" "1100 500000 1000000 300000 100 on" cpu-apply
rmdir "$C/cpufreq/policy2/cpuinfo_max_freq"; mv "$T/kept" "$C/cpufreq/policy2/cpuinfo_max_freq"
is "screen on" "1111 1000000 2000000 787200 300 off" ui on
mkdir -p "$C/cpu0/cpuidle/state1"
is "screen off, cores that sleep" "1111 1000000 2000000 300000 100 on" ui off
is "screen on again" "1111 1000000 2000000 787200 300 off" ui on
echo 500000 > "$C/cpufreq/policy0/scaling_max_freq"; is "overclock off" "1111 1000000 2000000 787200 300 off" overclock off
touch "$T/lib/saver"; is "Battery Saver" "1100 500000 1000000 300000 200 off" cpu-apply
echo "all as expected"
