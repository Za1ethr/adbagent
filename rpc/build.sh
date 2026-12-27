#!/bin/sh
set -eu
cd "$(dirname "$0")"
SDK="${ANDROID_SDK_ROOT:-/opt/android-sdk}"
BT="${BUILD_TOOLS:-/usr/lib/android-sdk/build-tools/29.0.3}"
AJ="$SDK/platforms/android-36/android.jar"
JAVAC="${JAVAC:-javac}"
rm -rf classes build
mkdir -p classes build
"$JAVAC" -source 8 -target 8 -bootclasspath "$AJ" -classpath "$AJ" \
  -d classes $(find java -name '*.java')
"$BT/dx" --dex --output=build/rpc.dex classes
cp build/rpc.dex rpc.dex
echo "built: $(pwd)/rpc.dex"
