#!/usr/bin/env bash
# Recreate the local vanilla Minecraft server used for verification.
#
# Established constraints (see docs/FINDINGS.md §12):
#   * RLIMIT_AS is hard-capped at 2 GB on the dev host, so the JVM needs
#     -XX:-UseCompressedClassPointers or it reserves 1 GB of class space
#     and dies before starting.
#   * MC 26.1 requires JDK 25 (class file 69). JDK 21 fails.
set -euo pipefail
cd "$(dirname "$0")/server"

MC_VERSION="${MC_VERSION:-26.1}"
JAVA="${JAVA:-java}"

# 1. Resolve the server jar from Mojang's manifest and verify its sha1.
if [ ! -f "server-$MC_VERSION.jar" ]; then
  META=$(curl -s "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json" \
    | python3 -c "import json,sys;v='$MC_VERSION';print([x['url'] for x in json.load(sys.stdin)['versions'] if x['id']==v][0])")
  URL=$(curl -s "$META" | python3 -c "import json,sys;print(json.load(sys.stdin)['downloads']['server']['url'])")
  SHA=$(curl -s "$META" | python3 -c "import json,sys;print(json.load(sys.stdin)['downloads']['server']['sha1'])")
  curl -sL -o "server-$MC_VERSION.jar" "$URL"
  echo "$SHA  server-$MC_VERSION.jar" | sha1sum -c -
fi

# 2. Accept the EULA and configure a flat, deterministic test world.
echo "eula=true" > eula.txt
cat > server.properties <<'PROPS'
online-mode=false
level-name=world
level-seed=1337
gamemode=survival
difficulty=normal
spawn-protection=0
view-distance=6
simulation-distance=4
max-players=4
spawn-monsters=true
max-tick-time=-1
pause-when-empty-seconds=0
PROPS

# 3. Boot with a footprint that fits inside the 2 GB address-space cap.
exec "$JAVA" \
  -Xshare:off -XX:-UseCompressedClassPointers -XX:-UsePerfData \
  -XX:MaxMetaspaceSize=144m -XX:ReservedCodeCacheSize=32m \
  -XX:MaxDirectMemorySize=96m -XX:+UseSerialGC -Xss512k -Xmx512m \
  -jar "server-$MC_VERSION.jar" nogui
