#!/bin/sh
# build.sh ENGINE_DIR OUT [TARGET]: builds the benchmark runner against the QuickJS sources in
# ENGINE_DIR, with the flags of servo-quickjs/build.rs for a production build without devtools.
# TARGET is "ohos" (default when OHOS_SDK_NATIVE is set): a static aarch64 binary made with the
# OpenHarmony SDK's compiler, or "host". Prints the size of the binary's text.
set -e
engine=$1
out=$2
target=${3:-${OHOS_SDK_NATIVE:+ohos}}
here=$(dirname "$0")
case ${target:-host} in
ohos)
    cc="$OHOS_SDK_NATIVE/llvm/bin/clang --target=aarch64-linux-ohos --sysroot=$OHOS_SDK_NATIVE/sysroot -static"
    size="$OHOS_SDK_NATIVE/llvm/bin/llvm-size"
    ;;
host)
    cc=${CC:-cc}
    size=size
    ;;
*)
    echo "unknown target $target" >&2
    exit 2
    ;;
esac
mkdir -p "$(dirname "$out")"
# The file names in the binary must not depend on where the sources are.
$cc ${BENCH_OPT:--O2} -fPIC -ffunction-sections -fdata-sections -fwrapv -w \
    -ffile-prefix-map="$engine"=quickjs -ffile-prefix-map="$here"=bench \
    -D_GNU_SOURCE -DCONFIG_VERSION="\"$(cat "$engine/VERSION")\"" -DJS_NAN_BOX_CHECK_POINTERS \
    -I"$engine" -o "$out" "$here/runner.c" \
    "$engine/quickjs.c" "$engine/dtoa.c" "$engine/libregexp.c" "$engine/libunicode.c" "$engine/cutils.c" \
    -lm -lpthread
$size "$out" | awk 'NR == 2 { print $1 }' > "$out.text-size"
