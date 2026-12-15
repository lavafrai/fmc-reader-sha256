set script-interpreter := ["uv", "run", "-q", "python"]

[arg("ru", long, value="locale-ru")]
[arg("haptic", long, value="haptic")]
build ru="" haptic="": (_app "build" ru haptic)

[arg("ru", long, value="locale-ru")]
[arg("haptic", long, value="haptic")]
build-diagnostics ru="" haptic="": (_app "build-diagnostics" ru haptic)

select: (_app "select" "" "")

[arg("ru", long, value="locale-ru")]
[arg("haptic", long, value="haptic")]
run ru="" haptic="": (_app "run" ru haptic)

[script]
cli:
    import json
    import subprocess
    from pathlib import Path

    version = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line[6:] for line in version.splitlines() if line.startswith("host: "))
    flags = json.dumps([f"--remap-path-prefix={Path.home()}=/build/reader"], ensure_ascii=False)
    subprocess.check_call(["cargo", "build", "--release", "--locked", "--target", host,
                           "--config", f"target.{host}.rustflags={flags}", "-p", "reader-cli"])

[script]
test:
    import os
    import subprocess
    from pathlib import Path

    version = subprocess.check_output(["rustc", "-vV"], text=True)
    host = next(line[6:] for line in version.splitlines() if line.startswith("host: "))
    fixture = Path(os.environ.get("SANS32_FONT", "target/sans32.font")).resolve()

    if fixture.is_file():
        os.environ["SANS32_FONT"] = str(fixture)
        test_args = ["--", "--include-ignored"]
    else:
        print("Skipping original-font checks. Set SANS32_FONT to a local sans32.font.", flush=True)
        test_args = []

    test = ["cargo", "test", "--locked", "--target", host]
    for flags in (["--workspace"], ["--workspace", "--all-features"], ["-p", "reader-text", "--no-default-features"]):
        print(f"Testing {' '.join(flags)}", flush=True)
        subprocess.check_call([*test, *flags, *test_args])

[script]
setup:
    from subprocess import check_call

    check_call(["cargo", "fetch", "--locked"])

[script]
_app $action $language $haptic:
    import json
    import os
    import sys
    from pathlib import Path
    from subprocess import PIPE, run
    from tempfile import TemporaryDirectory

    def command(*args, capture=False):
        result = run(args, stdout=PIPE if capture else None)
        if result.returncode:
            sys.exit(result.returncode)
        return result.stdout

    action = os.environ["action"]
    language = os.environ.get("language", "")
    metadata = command("cargo", "metadata", "--locked", "--format-version", "1", capture=True)
    meta = json.loads(metadata)
    target = Path(meta["target_directory"])
    watch = target / "watch.txt"
    sdk = next(p for p in meta["packages"] if p["name"] == "cmf-wp2-app")
    os.environ["UV_PROJECT_ENVIRONMENT"] = str(target / "wp2apps-venv")
    sdk_root = Path(sdk["manifest_path"]).parents[2]
    wp2 = ["uv", "run", "--locked", "--project", sdk_root, "wp2apps"]

    if action == "select":
        print("Scanning for CMF watches...", flush=True)
        devices = json.loads(command(*wp2, "scan", "--show-address", capture=True))["devices"]
        if not devices:
            sys.exit("No CMF watches found.")

        choices = {}
        for index, device in enumerate(devices, 1):
            print(f"{index}. {device['name']}  {device['address']}  {device['rssi']} dBm")
            choices[str(index)] = device["address"]

        try:
            address = choices.get(input("Watch number: ").strip())
        except (EOFError, KeyboardInterrupt):
            sys.exit("Selection cancelled.")

        if not address:
            sys.exit("Invalid selection.")
        watch.write_text(address)
        sys.exit(0)

    if action == "run":
        address = watch.read_text().strip() if watch.exists() else ""
        if not address:
            sys.exit("Run 'just select' first.")

    app = "fmc-reader"
    source_version = next(p["version"] for p in meta["packages"] if p["name"] == app)
    major, minor, patch = map(int, os.environ.get("READER_BUILD_VERSION", source_version).split("."))
    if not (0 <= major <= 999 and 0 <= minor <= 99 and 0 <= patch <= 99):
        sys.exit("Reader package versions must fit M[0..999].m[0..99].p[0..99]")
    package_version = major * 10000 + minor * 100 + patch
    elf = target / "thumbv7em-none-eabi" / "release" / app
    lib = Path(command("rustc", "--print", "target-libdir", capture=True).decode().strip())
    objcopy = lib.parent / "bin/llvm-objcopy"

    diagnostics = action == "build-diagnostics"
    flags = ["--features", "diagnostics"] if diagnostics else []
    haptic = os.environ.get("haptic", "")
    for feature in (language, haptic):
        if feature:
            flags.extend(["--features", feature])
    command("cargo", "build", "--release", "--locked", *flags)

    suffix = "-diagnostics" if diagnostics else ""
    if language:
        suffix += "-ru"
    if haptic:
        suffix += "-haptic"
    with TemporaryDirectory(dir=target) as tmp:
        image = Path(tmp) / f"{app}.bin"
        package = Path(tmp) / f"{app}{suffix}.wp2app"
        command(
            objcopy, "-O", "binary",
            "--set-section-flags", ".data=alloc,load,contents",
            elf, image,
        )
        # Source locations in panic messages can contain the builder's home.
        # Preserve every byte offset used by the linked image and relocations.
        home = os.fsencode(Path.home())
        public = b"/build/reader".ljust(len(home), b"/")[:len(home)]
        raw = image.read_bytes()
        for folder in (".cargo", ".rustup"):
            marker = os.fsencode(os.sep + folder + os.sep)
            raw = raw.replace(home + marker, public + marker)
        if len(home) > 4 and home in raw:
            sys.exit("Unexpected home path in app image")
        image.write_bytes(raw)
        command(
            *wp2, "pack", image,
            "--elf", elf, "--name", "Reader", "--version", str(package_version), "--output", package,
        )
        info = json.loads(command(*wp2, "info", package, capture=True))
        if info["image_size"] > 128 * 1024:
            sys.exit("Reader exceeds the 128 KiB app image limit")
        print(f"Image {info['image_size']} B, package {package.stat().st_size} B")
        output = package.replace(target / package.name)

    print(output, flush=True)

    if action == "run":
        command(*wp2, "install", output, "--address", address)
