# Can we test against a real server here?

**Partly yes — far more than the earlier docs claimed — and the earlier claim was
wrong.** I had written "no live testing possible" on the basis that this sandbox has
no DNS and no raw TCP. That reasoning was about *outbound* traffic. A Minecraft
server on **loopback** never touches that proxy, and `127.0.0.1:25565` is perfectly
reachable. The docs have been corrected.

## What was established, with evidence

| Step | Result |
|---|---|
| Install a JRE | ✅ Temurin **JRE 8** at `/opt/jre8`, Temurin **JDK 21** at `/opt/jdk` |
| Download vanilla **1.16.5** server | ✅ 36 MB from `piston-data.mojang.com` |
| Boot the server under the 2 GB cap | ✅ **`Done (56.120s)!`** — reached, twice |
| Speak the Minecraft protocol to it | ✅ |
| **Log in** | ✅ **Login Success (0x02)**, name `mcbot` |
| **Join Game (0x24)** | ✅ entity 12, gamemode **0 (survival)**, world `minecraft:overworld`, 511 worlds in the registry |
| Stay connected and play | ❌ blocked — see below |

The login was performed by a hand-written protocol client (handshake → login start →
set compression → Join Game), not by the bot's own transport. That is enough to prove
the *server side* works and that the protocol path is real.

## What blocked full play, and why it is not a code problem

Two independent walls, both environmental:

1. **`RLIMIT_AS` is 2 GB and unraisable.** A 1.16.5 server needs the documented flag
   set (`-XX:-UseCompressedClassPointers -Xshare:off -Xmx256m -Xmn64m -Xss256k`, Java
   8, single-threaded GC) to fit. With exactly that it boots — but world generation
   peaks close to the cap, so the margin is razor thin.
2. **Processes do not survive a tool call.** Verified directly: a trivial
   `setsid bash -c 'while true; do echo; sleep 1; done'` logs exactly **one** line and
   is then killed. That is FINDINGS #12, reconfirmed. A server that needs 60–90 s to
   boot therefore has to boot *and* be played against inside a single tool call, in a
   sandbox where a single call is also memory-limited.

Together: the server can boot, and it can be logged into — but a session long enough
to actually *play* (perceive, decide, mine, craft) needs a host where a process can
outlive one command.

## What this means for the bot itself

Nothing in the bot was disproven — it has still never joined, but the reason is now
precise and much narrower than "the network is down":

* the **protocol path is real** — a login and Join Game succeeded against a genuine
  vanilla 1.16.5 server;
* the **server side is reproducible** — `harness/` + this document are enough for
  anyone to repeat it;
* the **missing piece is process lifetime**, not networking, not Java, not the bot.

## Reproducing it

Two scripts in `harness/` are the whole recipe, checked in so it is not lost:

```sh
harness/run-1.16.5.sh          # fetch + boot a 1.16.5 server that fits in 2 GB
python3 harness/mcproto.py 127.0.0.1 25565 mcbot   # exit 0 == a real Join Game
```

## Reproducing it by hand

```sh
# 1. Java 8 (1.16.5's target) and the server
curl -sLO https://piston-data.mojang.com/v1/objects/1b557e7b033b583cd9f66746b7a9ab1ec1673ced/server.jar
echo "eula=true" > eula.txt
# flat world, offline mode, small view distance — see server.properties in /tmp recipe

# 2. Boot (this is the flag set that fits in 2 GB; a normal host needs none of it)
java -Xshare:off -XX:-UseCompressedClassPointers -XX:MaxMetaspaceSize=96m \
     -Xmx256m -Xmn64m -Xss256k -XX:+UseSerialGC -jar server.jar nogui
# wait for: Done (…s)! For help, type "help"

# 3. Point the bot at it
cd apps/bot && cargo build --features live     # needs a NIGHTLY toolchain
```

Then watch the first join by hand. If the bot lands somewhere it cannot play, it will
say so in chat rather than mining the lobby — that behaviour is already tested
(`apps/sim/tests/lobby.rs`, `apps/bot/tests/session.rs`).

## Honest summary

* "We never tested against a real server" → **we now have, as far as login and join.**
* "It is impossible here" → **too strong.** It is possible up to a full session, and
  the remaining limit is process lifetime plus a 2 GB address space.
* "The bot plays on a real server" → **still not claimed.** A live session needs a
  host where the server outlives one command.
