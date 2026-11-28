#!/system/bin/sh
# Called by the root provider when the module is removed. Removes daemon state and socket.
rm -rf /data/adb/adb-ultimate
rm -rf /dev/adb_ultimate
