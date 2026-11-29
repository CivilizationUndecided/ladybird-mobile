#!/bin/sh
# Build the browser and install it on the phone next to Ladybird.
#   ./deploy.sh          build kite-browser, install it into /opt/ladybird/bin, plus its desktop entry and icon
#   ./deploy.sh engine   also rebuild Ladybird (with the bridge) and replace the whole /opt/ladybird tree
# The phone: $PHONE, else the first that answers of USB (172.16.42.1), bronco.local and Wi-Fi (192.168.1.249).
# Nothing is replaced unless its copy on the phone arrived whole (sizes, file count) and is not empty.
set -e
D=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$D/../.." && pwd)
SSH="ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o BatchMode=yes -o ConnectTimeout=5"
HOST=
for H in ${PHONE:-172.16.42.1 bronco.local 192.168.1.249}; do
	if $SSH "root@$H" true 2>/dev/null; then HOST=$H; break; fi
done
[ -n "$HOST" ] || { echo "deploy: phone not reachable" >&2; exit 1; }
echo "deploy: phone at $HOST"
P="$SSH root@$HOST"

# put <local file> <path on the phone> [mode]: copy beside it, check the size, then swap it in.
put() {
	[ -s "$1" ] || { echo "deploy: $1 is missing or empty" >&2; exit 1; }
	size=$(stat -c %s "$1")
	$P "mkdir -p '$(dirname "$2")' && cat > '$2.new' && [ \$(stat -c %s '$2.new') = $size ] && chmod ${3:-644} '$2.new' && mv '$2.new' '$2' && ls -la '$2'" < "$1"
}

if [ "$1" = engine ]; then
	"$ROOT/tools/ladybird-cross" stage
fi
"$ROOT/tools/app-cross" browser
B="$D/target/aarch64-unknown-linux-gnu/release/kite-browser"
[ -s "$B" ] || { echo "deploy: no kite-browser build" >&2; exit 1; }

if [ "$1" = engine ]; then
	S="$ROOT/apps/ladybird/Build/phone/stage/opt"
	install -m 755 "$B" "$S/ladybird/bin/kite-browser"
	N=$(cd "$S" && find ladybird -type f | wc -l)
	[ "$N" -gt 100 ] && [ -s "$S/ladybird/lib/libladybird-bridge.so" ] || { echo "deploy: the staged tree looks incomplete ($N files)" >&2; exit 1; }
	# Unpack beside the old tree, count, then swap (the old tree stays until the new one is in place).
	(cd "$S" && tar -c ladybird) | $P "rm -rf /opt/ladybird.new && mkdir -p /opt/ladybird.new &&
		tar -x -C /opt/ladybird.new --strip-components=1 --no-same-owner &&
		n=\$(find /opt/ladybird.new -type f | wc -l) && [ \"\$n\" = $N ] &&
		[ -s /opt/ladybird.new/bin/kite-browser ] && [ -s /opt/ladybird.new/lib/libladybird-bridge.so ] &&
		rm -rf /opt/ladybird.old && { [ ! -e /opt/ladybird ] || mv /opt/ladybird /opt/ladybird.old; } &&
		mv /opt/ladybird.new /opt/ladybird && rm -rf /opt/ladybird.old && echo \"deploy: /opt/ladybird \$n files\" && du -sh /opt/ladybird"
else
	put "$B" /opt/ladybird/bin/kite-browser 755
fi
put "$D/dist/kite-browser.desktop" /usr/share/applications/kite-browser.desktop
put "$D/dist/ladybird.svg" /usr/share/icons/hicolor/scalable/apps/ladybird.svg
