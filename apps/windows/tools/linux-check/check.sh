#!/bin/sh
# Checks the Windows app on Linux or macOS, where WinUI's XAML compiler
# (a Windows program) can't run: compiles the C# against stubs for what
# the XAML compiler would generate, then checks the XAML against WinUI's
# metadata (element types, properties, events, enum values, handlers in
# the code-behind, resource keys). Only a Windows build proves the XAML
# compiles; CI does that. Needs the .NET SDK and python3.
set -e
tools=$(cd "$(dirname "$0")" && pwd)
app=$(cd "$tools/../.." && pwd)
stubs="${TMPDIR:-/tmp}/watchip-xaml-stubs.g.cs"
log="${TMPDIR:-/tmp}/watchip-linux-check.log"

python3 "$tools/stubs.py" "$app/src/Watchip" "$stubs"
echo "Compiling the app's C#..."
# The Windows SDK projection that current .NET SDKs on Windows bring, so
# CsWinRT's analyzers match a Windows build's (older SDKs bring an older one).
if ! dotnet build "$app/src/Watchip/Watchip.csproj" -p:Platform=x64 \
    -p:WindowsSdkPackageVersion="${WINDOWS_SDK_PACKAGE_VERSION:-10.0.22621.87}" \
    -p:ManifestTool="$tools/mt.sh" -p:EnableDefaultPageItems=false \
    -p:EnableDefaultApplicationDefinition=false -p:CheckStubs="$stubs" \
    -p:CustomAfterMicrosoftCommonTargets="$tools/Stubs.targets" -t:Compile >"$log" 2>&1; then
  grep -E "error|warning" "$log" | sed "s| \[$app/.*||" | sort -u
  echo "The C# doesn't compile (full log: $log)."
  exit 1
fi

dll=$(ls -t "$app"/src/Watchip/obj/x64/Debug/net*-windows*/*/Watchip.dll | head -n 1)
refs=$(python3 - "$app/src/Watchip/obj/project.assets.json" <<'PY'
import glob, json, os, sys
assets = json.load(open(sys.argv[1]))
root = next(iter(assets["packageFolders"]))
dirs = []
for name, lib in assets["libraries"].items():
    if lib["type"] == "package" and name.split("/")[0] in (
        "Microsoft.WindowsAppSDK.WinUI", "Microsoft.WindowsAppSDK.Foundation",
        "Microsoft.WindowsAppSDK.InteractiveExperiences"):
        dirs += glob.glob(os.path.join(root, lib["path"], "lib", "net*-windows*"))
# The Windows SDK projection (a targeting pack, so not in the assets file).
sdk = sorted(glob.glob(os.path.join(root, "microsoft.windows.sdk.net.ref", "10.0.22621.*", "lib", "net8.0")),
             key=lambda p: int(p.split(os.sep)[-3].split(".")[-1].split("-")[0]))
dirs += sdk[-1:]
print("\n".join(dirs))
PY
)
core=$(dirname "$(ls -t "$app"/src/Watchip.Core/bin/Debug/net*/Watchip.Core.dll | head -n 1)")
echo "Checking the XAML..."
# WinUI's own folder comes first: generic.xaml (its resource keys) is found there.
winui=$(echo "$refs" | grep -i "windowsappsdk.winui")
others=$(echo "$refs" | grep -vi "windowsappsdk.winui")
# shellcheck disable=SC2086
dotnet run --project "$tools/XamlCheck" -- "$app/src/Watchip" "$dll" "$winui" $others "$core"
