# Run the desktop app on Mutinynet (the default network).
desktop:
    cargo run

# Run the desktop app on mainnet.
desktop-mainnet:
    cargo run --no-default-features --features mainnet

# Run the desktop app on regtest.
desktop-regtest:
    cargo run --no-default-features --features regtest

# Build a release APK in android/app/build/outputs/apk/release (network: mainnet, mutinynet or regtest).
apk network="mutinynet":
    cd android && ./gradlew :app:assembleRelease -Pnetwork={{network}}

# Build the Android app and install it on every connected adb device.
android network="mutinynet":
    #!/usr/bin/env bash
    set -euo pipefail

    export ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/opt/android-sdk}}"
    export ANDROID_SDK_ROOT="$ANDROID_HOME"
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-$ANDROID_HOME/ndk/28.2.13676358}"

    rustup target add aarch64-linux-android x86_64-linux-android

    ./android/gradlew -p android assembleDebug -Pnetwork={{network}} -PrustAbis=arm64-v8a,x86_64

    apk="android/app/build/outputs/apk/debug/app-debug.apk"
    if [[ ! -f "$apk" ]]; then
        echo "APK not found: $apk" >&2
        exit 1
    fi

    mapfile -t devices < <(adb devices | awk 'NR > 1 && $2 == "device" { print $1 }')
    if (( ${#devices[@]} == 0 )); then
        echo "No connected adb devices." >&2
        exit 1
    fi

    failed=0
    for serial in "${devices[@]}"; do
        echo "Installing on $serial"
        if ! adb -s "$serial" install -r "$apk"; then
            failed=1
        fi
    done
    exit "$failed"
