"""Check the downloadable kits on a runner with no Qwain checkout or user profile."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
import zipfile

from check_dependencies import check


# Use the actual extension's project loader, with the same executable a user
# would see offered by VS Code. No npm install, editor mocks or source imports.
BRIDGE = r"""
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const { pathToFileURL } = require('node:url');
const [file, binary, dir] = process.argv.slice(1);
const core = require(file);
assert.equal(core.installedPath(), binary);
const uri = name => pathToFileURL(path.join(dir, name)).href;
const main = { uri: uri('main.qw'), text: fs.readFileSync(path.join(dir, 'main.qw'), 'utf8') };
const project = () => core.diskProject(dir, 'default', uri, [main]);
(async () => {
    const source = fs.readFileSync(path.join(dir, '../shop/properties.qw'), 'utf8');
    const report = await core.request(binary, source, 'gaps', 'vote');
    assert.equal(report.schema, 'qwain.gaps.v1');
    assert.equal(report.questions[0].kind, 'property');
    assert.equal(report.questions[0].example, '(3, 7) => ?');
    const args = ['vote', '(3, 7)', '1'];
    const requirement = await core.request(binary, source, 'answer-gap', args);
    assert.equal(requirement.status, 'fails');
    assert.equal(requirement.actual, '0');
    const { gapEdit } = require(path.join(path.dirname(file), 'gaps.cjs'));
    assert.deepEqual(gapEdit(source, ...args, requirement), { line: 7, insert: '\t\t(3, 7) => 1\n' });
    const conflict = source.replace('\t\t(6, 6) => 0', '\t\t(3, 7) => 0');
    await assert.rejects(core.request(binary, conflict, 'inspect'), error => {
        assert.equal(error.conflict.property, 'symmetric(x, y)');
        assert.deepEqual(error.conflict.examples, ['(7, 3) => 1', '(3, 7) => 0']);
        return true;
    });
    await assert.rejects(core.inspectProject(binary, project(), main.uri), /deps\.missing/);
    assert.ok(!fs.existsSync(path.join(dir, 'vendor')));
    require('node:child_process').execFileSync(binary, ['deps', 'restore'], {cwd: dir});
    const group = project();
    const index = await core.inspectProject(binary, group, main.uri);
    assert.equal(index.project.pinned.size, 2);
    assert.deepEqual((await group.agentFiles(binary)).map(f => f.path), ['offer.qw']);
    assert.deepEqual((await core.projectRun(binary, index, 'test')).failures, []);
    const deps = require(path.join(path.dirname(file), 'dependency.cjs'));
    const spec = { name: 'postage', version: '0.3.0', source: 'packages/capped',
                   query: 'checkout(0..121)', entry: 'default' };
    const plan = await deps.request(binary, dir, spec);
    assert.equal(plan.tests, null);
    const review = await deps.request(binary, dir, spec, { revision: plan.probe.revision });
    const question = review.probe.question;
    assert.equal(question.call, 'checkout(100)');
    assert.ok(!JSON.stringify(review).includes('Fee '));
    const answer = await deps.request(binary, dir, spec, { question, answer: 'Fee 5' });
    assert.equal(answer.probe.decision.selected, 'candidate');
    assert.equal(answer.probe.decision.example, '100 => "Fee 5"');
    assert.equal(answer.exported, false);
    await group.confirmDisk(binary);
    fs.appendFileSync(path.join(dir, 'vendor/postage/rates.qw'), '\n# local edit\n');
    await assert.rejects(group.confirmDisk(binary), /deps\.modified/);
    console.log('The VSIX confirmed a new example with the installed CLI and rejected a changed dependency.');
})().catch(error => { console.error(error); process.exitCode = 1; });
"""


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def check_editor_pair(kit, executable, vsix, home, env):
    # The installer must look for this exact extension beside its own CLI.
    # PATH is empty, so neither probe can start VS Code or install anything.
    def expect(message):
        response = subprocess.run([executable, "install", "--vscode", "--no-path"],
                                  cwd=home, env=env, capture_output=True, timeout=30)
        if response.returncode != 2 or message not in response.stderr:
            raise ValueError(f"Unexpected extension selection: {response!r}")

    correct = kit / vsix.name
    older = kit / "qwain-vscode-0.0.1.vsix"
    if older.exists():
        raise ValueError("Unexpected older extension in the kit")
    correct.rename(older)
    try:
        # A correctly named file in the working directory is no substitute.
        shutil.copyfile(vsix, home / vsix.name)
        expect(b"Run install --vscode from the extracted Qwain editor kit")
    finally:
        older.rename(correct)
    expect(b"Add the VS Code command")


def check_reported_version(executable, vsix, home, env, version):
    # Simulate a successful VSIX command that leaves a different version installed.
    folder = home / "editor commands"
    folder.mkdir()
    if os.name == "nt":
        launcher = folder / "code.cmd"
        launcher.write_text(
            '@echo off\nif "%~1"=="--install-extension" exit /b 0\n'
            'if not "%~1 %~2"=="--list-extensions --show-versions" exit /b 1\n'
            'echo other.private@9.0.0\necho qwain-language.qwain@%REPORTED%\nexit /b %LIST_STATUS%\n',
            encoding="ascii")
    else:
        launcher = folder / "code"
        launcher.write_text(
            '#!/bin/sh\n[ "$1" = "--install-extension" ] && exit 0\n'
            '[ "$*" = "--list-extensions --show-versions" ] || exit 1\n'
            'echo other.private@9.0.0\necho "qwain-language.qwain@$REPORTED"\nexit "$LIST_STATUS"\n',
            encoding="ascii")
        launcher.chmod(0o700)
    for reported, status, expected, message in [
        (version, 0, 0, f"VS Code reports Qwain {version}."),
        ("0.0.1", 0, 2, f"VS Code reports Qwain 0.0.1, expected {version}"),
        (version, 1, 2, "Could not confirm Qwain"),
        ("unknown", 0, 2, "Could not confirm Qwain"),
    ]:
        result = subprocess.run([executable, "install", "--vscode", "--no-path"],
                                cwd=home, capture_output=True, timeout=30,
                                env=dict(env, PATH=str(folder), REPORTED=reported, LIST_STATUS=str(status)))
        output = result.stdout + result.stderr
        if result.returncode != expected or message.encode() not in output or b"other.private" in output:
            raise ValueError(f"Incorrect editor status for {reported} (list exit {status})")
        if reported == "0.0.1" and vsix.name.encode() not in output:
            raise ValueError("Missing recovery instructions for the local VSIX")


def unpack(archive, dest):
    # These are build artifacts from this workflow. Refuse paths or links
    # that could put files outside the temporary install directory.
    if archive.suffix in (".zip", ".vsix"):
        with zipfile.ZipFile(archive) as z:
            for name in z.namelist():
                if not (dest / name).resolve().is_relative_to(dest) or "\\" in name:
                    raise ValueError(f"Unexpected member {name}")
            z.extractall(dest)
    else:
        with tarfile.open(archive, "r:gz") as tar:
            if any(not (m.isfile() or m.isdir()) for m in tar):
                raise ValueError("Unexpected links in kit")
            tar.extractall(dest, filter="data")


def install(root, commit):
    windows = os.name == "nt"
    suffix = "zip" if windows else "tar.gz"
    host = "x86_64-pc-windows-msvc" if windows else "x86_64-unknown-linux-gnu"
    cli, = root.rglob(f"qwain-0.*-{host}.{suffix}")
    editors, = root.rglob(f"qwain-editors-*-{host}.{suffix}")
    vsix, = root.rglob("qwain-vscode-*.vsix")
    for item in (cli, editors, vsix):
        sums = item.with_name(item.name + ".sha256" if item == cli else "SHA256SUMS")
        if f"{digest(item)}  {item.name}" not in sums.read_text(encoding="ascii").splitlines():
            raise ValueError(f"Checksum mismatch for {item.name}")
    with zipfile.ZipFile(vsix) as package:
        extension = json.loads(package.read("extension/package.json"))["version"]
    if (vsix.name != f"qwain-vscode-{extension}.vsix"
            or editors.name != f"qwain-editors-{extension}-{host}.{suffix}"):
        raise ValueError("Extension and archive versions differ")
    node = shutil.which("node")
    if not node:
        raise SystemExit("Node is required to exercise the editor bridge")
    with TemporaryDirectory(prefix="qwain kits ") as temp:
        work = Path(temp).resolve()
        home = work / "fresh profile"
        home.mkdir()
        env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "TEMP", "TMP") if k in os.environ}
        env.update(PATH="", HOME=str(home), LOCALAPPDATA=str(home), USERPROFILE=str(home))
        installed = home / ("Qwain/bin/qwain.exe" if windows else ".local/bin/qwain")
        for archive, folder in [(cli, "cli"), (editors, "editor")]:
            kit = work / folder
            unpack(archive, kit)
            executable = kit / installed.name
            version = subprocess.check_output([executable, "--version"], cwd=home, env=env,
                                              timeout=30, text=True).strip().removeprefix("qwain ")
            if cli.name != f"qwain-{version}-{host}.{suffix}":
                raise ValueError("CLI and archive versions differ")
            if archive == cli:
                if (kit / "SOURCE_COMMIT").read_text(encoding="ascii").strip() != commit:
                    raise ValueError("Unexpected CLI revision")
            else:
                build = json.loads((kit / "build.json").read_bytes())
                if (build["commit"] != commit or build["host"] != host or build["cli"] != version
                        or build["extension"] != extension
                        or digest(kit / vsix.name) != digest(vsix)):
                    raise ValueError("Unexpected editor revision")
                check_editor_pair(kit, executable, vsix, home, env)
                check_reported_version(executable, vsix, home, env, extension)
            for _ in range(2):
                subprocess.run([executable, "install", "--no-path"], cwd=home, env=env, check=True, timeout=30)
                if digest(installed) != digest(executable):
                    raise ValueError("Installed CLI differs from the kit")
            shop = kit / "examples/shop"
            explanation = json.loads(subprocess.check_output(
                [installed, "repair", "boundary.qw", "4", "--explain", "--json"],
                cwd=shop, env=env, timeout=30))
            if not any(t["status"] == "verified" and t["replacement"] == "total >= 50"
                       for t in explanation["trials"]):
                raise ValueError("The installed CLI could not explain the shipping fix")
            check(installed, kit / "examples/postage")
        unpack(vsix, work / "vsix")
        bridge = work / "vsix/extension/src/core.cjs"
        if digest(bridge) != digest(kit / "editors/vscode/src/core.cjs"):
            raise ValueError("LSP and VSIX bridges differ")
        subprocess.run([node, "-e", BRIDGE, bridge, installed, kit / "examples/postage"],
                       cwd=home, env=env, check=True, timeout=60)


if __name__ == "__main__":
    if any((Path(__file__).resolve().parents[1] / path).exists() for path in ("crates", "examples", "Cargo.toml")):
        raise SystemExit("Use a fresh machine with only the install checks and downloaded artifacts")
    install(Path(sys.argv[1]).resolve(), sys.argv[2])
