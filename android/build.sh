#!/bin/bash
set -e
cd "$(dirname "$0")"
kinds=${1:-arm64 arm32}
out="${CARGO_TARGET_DIR:-target}"
rm -rf app/src/main/jniLibs
for kind in $kinds; do
    case $kind in
        arm64) target=aarch64-linux-android dir=arm64-v8a ;;
        arm32) target=armv7-linux-androideabi dir=armeabi-v7a ;;
        *) echo "unknown kind: $kind" >&2; exit 1 ;;
    esac
    cargo rustc --lib --crate-type cdylib --release --target $target
    mkdir -p app/src/main/jniLibs/$dir
    cp "$out/$target/release/libriff_android.so" app/src/main/jniLibs/$dir/
done
mode=${RIFF_ANDROID_KEYS:+release}
mode=${mode:-debug}
gradle --no-daemon -q "assemble${mode^}"
ls -l app/build/outputs/apk/$mode/*.apk
