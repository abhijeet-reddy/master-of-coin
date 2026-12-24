#!/usr/bin/env bash
# Memory read test (#127): cold-start a server, send N authenticated reads with ZERO writes,
# and sample the container's own cgroup after every burst.
#
# Usage: backend/scripts/memory-read-test.sh <container> <port> <bearer> [rounds] [concurrency]
#   <container>   a freshly started server container (cold, so the curve starts at the bottom)
#   <bearer>      a JWT or an API key (moc_...); API keys exercise the per-request auth path
#   rounds        bursts to send (default 6); concurrency = requests per burst (default 19,
#                 the size of the prod burst in #127)
#
# Reports `anon` (the pressure) with `file` (reclaimable page cache) beside it, plus the
# cgroup's `memory.events` max/oom_kill counters. `docker stats` is NOT used: it counts
# active page cache and lags the cgroup (see #127). If the container dies, the script says
# so and prints Docker's OOMKilled flag instead of reading a restarted process's counters.
set -u
C=$1; PORT=$2; TOKEN=$3; ROUNDS=${4:-6}; PAR=${5:-19}
B="http://localhost:$PORT/api/v1"

mem() {
  docker exec "$C" sh -c '
    s=/sys/fs/cgroup/memory.stat; e=/sys/fs/cgroup/memory.events
    a=$(grep "^anon " $s | cut -d" " -f2); f=$(grep "^file " $s | cut -d" " -f2)
    echo "anon_mib=$((a/1048576)) file_mib=$((f/1048576)) max=$(grep "^max " $e | cut -d" " -f2) oom_kill=$(grep "^oom_kill " $e | cut -d" " -f2)"' 2>/dev/null \
  || echo "DEAD oomkilled=$(docker inspect -f '{{.State.OOMKilled}}' "$C") exit=$(docker inspect -f '{{.State.ExitCode}}' "$C")"
}

URLS="$B/transactions?limit=1000&start_date=2026-01-01T00:00:00Z&end_date=2026-12-31T23:59:59Z
$B/transactions?limit=1000&offset=0
$B/transactions?limit=50
$B/transactions?limit=1000&start_date=2026-06-01T00:00:00Z&end_date=2026-12-31T23:59:59Z"
NU=$(echo "$URLS" | wc -l | tr -d ' ')

echo "round 0 reads=0 $(mem)"
total=0
for r in $(seq 1 "$ROUNDS"); do
  codes=$(for i in $(seq 1 "$PAR"); do echo "$URLS" | sed -n "$(( (i % NU) + 1 ))p"; done \
    | AUTH="Authorization: Bearer $TOKEN" xargs -P "$PAR" -n 1 sh -c 'curl -s -o /dev/null -w "%{http_code}\n" -H "$AUTH" "$0"' \
    | sort | uniq -c | tr -s ' \n' ' ')
  total=$((total + PAR))
  echo "round $r reads=$total $(mem) codes=[$codes]"
done
sleep 5
echo "idle+5s reads=$total $(mem) restarts=$(docker inspect -f '{{.RestartCount}}' "$C")"
