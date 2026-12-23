#!/bin/sh
set -eu
namespace=${1:-santa-lab-demo}
lab=${2:-christmas}
out=${3:-captures/$(date +%Y%m%d-%H%M%S)}
child=${4:-child}
case "$child" in ""|*[!a-z0-9_-]*) echo 'invalid child ID' >&2; exit 1;; esac
kube() { kubectl -n "$namespace" "$@"; }
kube wait --for=jsonpath='{.status.phase}'=Ready "networklab/$lab" --timeout=90s
uid=$(kube get networklab "$lab" -o jsonpath='{.metadata.uid}')
pod=$(kube get pods -l "network.santa.dev/lab=$uid" -o jsonpath='{.items[*].metadata.name}')
test "$pod" = "lab-$uid-lab"
kube wait --for=condition=Ready "pod/$pod" --timeout=60s
# Ready can still describe the previous projection just after an edit.
tries=0
until kube exec "$pod" -- test -s "/run/santa/captures/$child/delivery.json" 2>/dev/null; do
    tries=$((tries+1))
    if [ "$tries" -ge 60 ]; then
        echo "No delivery for $child yet. Check the target and links in the lab." >&2
        exit 1
    fi
    sleep 1
done
mkdir -p "$(dirname "$out")"
mkdir "$out"
kube logs "$pod" > "$out/lab.log"
for file in topology.json delivery.json to-child.pcap to-api.pcap; do
    kube exec "$pod" -- cat "/run/santa/captures/$child/$file" > "$out/$file"
done
python3 "$(dirname "$0")/verify_capture.py" "$out"
echo "Saved $out"
