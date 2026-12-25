#!/bin/bash

# 1. Pull latest DB from S3 and Restore it cleanly
echo "🔄 [Stage 1] Attempting to restore storage from S3..."
python backup.py --restore

# 2. Start the internal backup listener on its own port: it used to squat on 5000,
# which is a port operators routinely hand to ApexKit via $PORT.
echo "🚀 [Stage 2] Starting local Backup API (Flask) on port ${BACKUP_API_PORT:-8000}..."
python backup.py --serve &

# 3. Start the main App
# Koyeb and Render inject the $PORT env variable. If empty, default to 7860.
BIND_PORT=${PORT:-7860}
echo "⚡ [Stage 3] Starting ApexKit on port $BIND_PORT..."
./apexkit --port $BIND_PORT &
APP_PID=$!

# `exec` used to hand PID 1 to ApexKit, so the graceful shutdown that follows a
# live upgrade took the replacement down with it.
while true; do
    # `wait` only works for children, and the replacement process is not one, so
    # block on the PID via /proc instead.
    tail --pid="$APP_PID" -f /dev/null 2>/dev/null
    sleep 2
    NEW_PID=$(pgrep -x apexkit | head -n 1)
    if [ -n "$NEW_PID" ] && [ "$NEW_PID" != "$APP_PID" ]; then
        echo "🔄 [Supervisor] Live upgrade handover complete. Supervising replacement (PID: $NEW_PID)"
        APP_PID=$NEW_PID
        continue
    fi
    break
done