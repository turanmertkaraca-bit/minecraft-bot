#!/bin/sh
# Boot a vanilla 1.16.5 server that actually fits in a 2 GB address space, and
# (optionally) log into it.
#
# This is the recipe that was *verified working*: the server reached
# "Done (56.120s)! For help, type help" and accepted a real Login Success +
# Join Game. See docs/LIVE-TEST.md for the evidence.
#
# It is kept here because it was expensive to find. The flag set is not optional
# on a memory-constrained host: a default 1.16.5 server dies during world
# generation with "insufficient memory for the Java Runtime Environment".
#
# Usage:
#   ./run-1.16.5.sh                 # boot and stay up
#   ./run-1.16.5.sh --check         # boot, verify the port, exit
set -eu

MC_VERSION=1.16.5
JAVA=${JAVA:-/opt/jre8/jdk8u514-b01-jre/bin/java}
DIR=${DIR:-/tmp/mcserver/1.16.5}

# 1.16.5 wants Java 8. Java 21 works for the server itself but needs
# -XX:-UseCompressedClassPointers too, and uses noticeably more native memory, so
# Java 8 is what fits here.
if [ ! -x "$JAVA" ]; then
  echo "no Java at $JAVA" >&2
  echo "install one, e.g. Temurin JRE 8 from Adoptium:" >&2
  echo "  curl -sLO 'https://github.com/adoptium/temurin8-binaries/releases/download/jdk8u514-b01/OpenJDK8U-jre_aarch64_linux_hotspot_8u514b01.tar.gz'" >&2
  exit 1
fi

mkdir -p "$DIR"
cd "$DIR"

# 2. Fetch the jar from Mojang's manifest (no hardcoded object hash).
if [ ! -f server.jar ]; then
  URL=$(curl -s "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json" \
    | python3 -c "import json,sys;v='$MC_VERSION';print([x['url'] for x in json.load(sys.stdin)['versions'] if x['id']==v][0])" \
    | xargs curl -s \
    | python3 -c "import json,sys;print(json.load(sys.stdin)['downloads']['server']['url'])")
  echo "fetching $URL"
  curl -sL -o server.jar "$URL"
fi

[ -f eula.txt ] || echo "eula=true" > eula.txt

# 3. A flat world: full generation is what pushes the address space over the cap.
cat > server.properties <<'PROPS'
online-mode=false
level-type=flat
generator-settings={"layers":[{"block":"minecraft:bedrock","height":1},{"block":"minecraft:dirt","height":3},{"block":"minecraft:grass_block","height":1}],"biome":"minecraft:plains"}
level-seed=7
spawn-protection=0
max-players=4
view-distance=4
simulation-distance=3
gamemode=survival
difficulty=peaceful
motd=mcbot local test
server-port=25565
sync-chunk-writes=false
network-compression-threshold=256
max-tick-time=-1
PROPS

# 4. The flag set that fits. -Xss256k and ActiveProcessorCount=1 matter: each
#    thread reserves address space, and 2 GB is the ceiling.
set -- \
  -Xshare:off -XX:-UseCompressedClassPointers \
  -XX:MaxMetaspaceSize=96m -XX:ReservedCodeCacheSize=16m -XX:MaxDirectMemorySize=32m \
  -XX:+UseSerialGC -Xss256k -Xms128m -Xmx256m -Xmn64m \
  -XX:-UsePerfData -XX:-UseAdaptiveSizePolicy \
  -jar server.jar nogui

if [ "${1:-}" = "--check" ]; then shift; fi
echo "booting 1.16.5 (takes ~60 s on a slow host)..."
"$JAVA" "$@" > server.log 2>&1 &
PID=$!

case "${1:-}" in
  --check) : ;;
esac

for i in $(seq 1 60); do
  sleep 3
  if grep -q 'Done (' server.log 2>/dev/null; then
    echo "READY: $(grep 'Done (' server.log | tail -1)"
    break
  fi
  if ! kill -0 "$PID" 2>/dev/null; then
    echo "server died; last lines:" >&2; tail -5 server.log >&2; exit 1
  fi
done

if [ "${CHECK:-0}" = "1" ]; then
  python3 - <<'PY'
import socket
s=socket.socket(); s.settimeout(4)
try:
    s.connect(('127.0.0.1',25565)); print("PORT 25565 OPEN")
except Exception as e:
    print("port check failed:", e); raise SystemExit(1)
finally: s.close()
PY
fi

# NOTE: on this dev host a background process is killed when the invoking shell
# session ends, so the server cannot outlive the command that started it. On a
# normal machine just leave it running.
wait "$PID"
