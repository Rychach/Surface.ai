#!/usr/bin/env bash
# Visual demonstration of Surface's route-relevant safety-alert algorithm.
#
# 1. In one terminal, start the HUD server:
#      cargo run -- hud-server 8787
# 2. Open http://127.0.0.1:8787 in a browser to watch the dashboard.
# 3. In another terminal, run this script:
#      ./demo_hazards.sh
#
# Watch the dashboard's "Nearby road hazards" and "Vehicle proximity" cards
# update live as each step below is sent to the server. Real Unix timestamps
# are used throughout so the GET /api/hazards/nearby endpoint (which checks
# freshness against wall-clock time) stays consistent with the POST /frame
# telemetry stream.
set -euo pipefail

HOST="${HUD_HOST:-127.0.0.1}"
PORT="${HUD_PORT:-8787}"
BASE="http://$HOST:$PORT"
NOW=$(date +%s)

echo "Surface safety-alert demo"
echo "Make sure 'cargo run -- hud-server $PORT' is running and $BASE is open in a browser."
echo "Starting in 3 seconds..."
sleep 3

post_frame() {
  curl -s -o /dev/null -w "POST /frame -> %{http_code}\n" \
    -X POST "$BASE/frame" \
    -H "Content-Type: application/json" \
    -d "$1"
}

echo
echo "1) Baseline: rider heading north, no hazards nearby."
post_frame "{
  \"timestamp_unix\": $NOW,
  \"gps\": {\"latitude\": 37.7749, \"longitude\": -122.4194, \"speed_kmh\": 40, \"accuracy_m\": 4, \"age_seconds\": 0.2, \"heading_deg\": 0},
  \"road\": {\"speed_limit_kmh\": 50, \"jurisdiction\": \"US-CA\", \"source\": \"demo\"},
  \"navigation_provider\": \"apple_maps\"
}"
sleep 4

echo
echo "2) Front sensor detects water on the road 50 m ahead."
post_frame "{
  \"timestamp_unix\": $((NOW + 10)),
  \"gps\": {\"latitude\": 37.7749, \"longitude\": -122.4194, \"speed_kmh\": 35, \"accuracy_m\": 4, \"age_seconds\": 0.2, \"heading_deg\": 0},
  \"road\": {\"speed_limit_kmh\": 50, \"jurisdiction\": \"US-CA\", \"source\": \"demo\"},
  \"navigation_provider\": \"apple_maps\",
  \"surface_observation\": {\"material\": \"water\", \"confidence\": 0.9, \"distance_m\": 50, \"sensor_id\": \"front-camera-1\", \"timestamp_unix\": $((NOW + 10))}
}"
sleep 4

echo
echo "3) Rider has moved closer; the hazard stays relevant without a fresh sensor hit."
post_frame "{
  \"timestamp_unix\": $((NOW + 20)),
  \"gps\": {\"latitude\": 37.77505, \"longitude\": -122.4194, \"speed_kmh\": 30, \"accuracy_m\": 4, \"age_seconds\": 0.2, \"heading_deg\": 0},
  \"road\": {\"speed_limit_kmh\": 50, \"jurisdiction\": \"US-CA\", \"source\": \"demo\"},
  \"navigation_provider\": \"apple_maps\"
}"
sleep 4

echo
echo "   Checking GET /api/hazards/nearby at the rider's current position..."
curl -s "$BASE/api/hazards/nearby?lat=37.77505&lon=-122.4194&heading=0"
echo
sleep 2

echo
echo "4) A car closes in fast directly behind the rider."
post_frame "{
  \"timestamp_unix\": $((NOW + 30)),
  \"gps\": {\"latitude\": 37.77505, \"longitude\": -122.4194, \"speed_kmh\": 30, \"accuracy_m\": 4, \"age_seconds\": 0.2, \"heading_deg\": 0},
  \"road\": {\"speed_limit_kmh\": 50, \"jurisdiction\": \"US-CA\", \"source\": \"demo\"},
  \"navigation_provider\": \"apple_maps\",
  \"proximity_observation\": {\"direction\": \"rear\", \"distance_m\": 9, \"closing_speed_kmh\": 28, \"confidence\": 0.9, \"sensor_id\": \"rear-radar-1\", \"timestamp_unix\": $((NOW + 30))}
}"
sleep 4

echo
echo "5) A car drifts close on the rider's left side."
post_frame "{
  \"timestamp_unix\": $((NOW + 40)),
  \"gps\": {\"latitude\": 37.77505, \"longitude\": -122.4194, \"speed_kmh\": 30, \"accuracy_m\": 4, \"age_seconds\": 0.2, \"heading_deg\": 0},
  \"road\": {\"speed_limit_kmh\": 50, \"jurisdiction\": \"US-CA\", \"source\": \"demo\"},
  \"navigation_provider\": \"apple_maps\",
  \"proximity_observation\": {\"direction\": \"left\", \"distance_m\": 25, \"closing_speed_kmh\": 14, \"confidence\": 0.85, \"sensor_id\": \"left-radar-1\", \"timestamp_unix\": $((NOW + 40))}
}"
sleep 4

echo
echo "6) Clear: no active vehicle threat; rider has passed the hazard."
post_frame "{
  \"timestamp_unix\": $((NOW + 50)),
  \"gps\": {\"latitude\": 37.7760, \"longitude\": -122.4194, \"speed_kmh\": 32, \"accuracy_m\": 4, \"age_seconds\": 0.2, \"heading_deg\": 0},
  \"road\": {\"speed_limit_kmh\": 50, \"jurisdiction\": \"US-CA\", \"source\": \"demo\"},
  \"navigation_provider\": \"apple_maps\"
}"

echo
echo "Demo complete. Inspect the final state with: curl $BASE/api/frame"
