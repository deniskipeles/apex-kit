#!/bin/bash

APP_STORAGE="/app/storage"
# This is the storage you mount just rename the path from `/data` -> `/data/storage` in the hf space ui when mounting
PERSISTENT_STORAGE="/data/storage"

echo "[Init] Setting up Hugging Face Storage Sync..."

# 1. Restore from persistent storage on boot
if [ -d "$PERSISTENT_STORAGE" ] && [ "$(ls -A $PERSISTENT_STORAGE 2>/dev/null)" ]; then
    echo "[Sync] Restoring data from persistent storage ($PERSISTENT_STORAGE) to NVMe ($APP_STORAGE)..."
    mkdir -p "$APP_STORAGE"
    # rsync is used because it is much faster and safer than cp
    rsync -a "$PERSISTENT_STORAGE/" "$APP_STORAGE/"
    echo "[Sync] Restore complete."
else
    echo "[Sync] No existing persistent data found. Starting fresh."
    mkdir -p "$APP_STORAGE"
    mkdir -p "$PERSISTENT_STORAGE"
fi

# Inject Replica ID if provided via Env Vars (Survives HF Space Restarts)
if [ -n "$APEX_REPLICA_ID" ]; then
    mkdir -p "$APP_STORAGE/system"
    echo "$APEX_REPLICA_ID" > "$APP_STORAGE/system/.replica_id"
    echo "[Init] Injected static Replica ID: $APEX_REPLICA_ID"
fi

# 2. Background Sync Loop (Every 5 minutes = 300 seconds)
sync_data() {
    while true; do
        sleep 300
        echo "[Sync] Backing up NVMe data to persistent storage..."
        # --delete ensures files deleted in the app are also removed from backup
        rsync -a --delete "$APP_STORAGE/" "$PERSISTENT_STORAGE/"
        echo "[Sync] Backup complete."
    done
}

# Start sync loop in the background
sync_data &
SYNC_PID=$!

# 3. Graceful Shutdown Handler (Catches Space restarts/pauses)
cleanup() {
    echo "[Shutdown] Caught stop signal. Stopping application..."
    kill -TERM "$APP_PID" 2>/dev/null
    wait "$APP_PID"
    
    echo "[Shutdown] Performing final data sync to persistent storage..."
    rsync -a --delete "$APP_STORAGE/" "$PERSISTENT_STORAGE/"
    echo "[Shutdown] Final sync complete. Safely exiting."
    
    kill -9 "$SYNC_PID" 2>/dev/null
    exit 0
}

# Trap termination signals to trigger the cleanup function
trap cleanup SIGINT SIGTERM

# 4. Start the application in the background so bash can listen for signals
echo "[App] Starting ApexKit on port ${PORT:-7860}..."
apexkit --port ${PORT:-7860} &
APP_PID=$!

# Stay attached across live upgrades: the upgraded process swaps the binary and
# spawns a replacement, so re-parent to the new PID instead of exiting and taking
# the replacement down with the container.
while true; do
    # `wait` only works for children, and the replacement process is not one, so
    # block on the PID via /proc instead.
    tail --pid="$APP_PID" -f /dev/null 2>/dev/null
    sleep 2
    NEW_PID=$(pgrep -x apexkit | head -n 1)
    if [ -n "$NEW_PID" ] && [ "$NEW_PID" != "$APP_PID" ]; then
        echo "[Supervisor] Live upgrade handover complete. Supervising replacement (PID: $NEW_PID)"
        APP_PID=$NEW_PID
        continue
    fi
    break
done

# If the app crashes or exits naturally, do a final sync before the container dies
echo "[App] Application exited. Syncing data before container stops..."
rsync -a --delete "$APP_STORAGE/" "$PERSISTENT_STORAGE/"
kill -9 "$SYNC_PID" 2>/dev/null