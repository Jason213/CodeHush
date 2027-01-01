"""列出随安装包发出去的 Rust 依赖和它们的许可原文，写到标准输出。

用法：python3 scripts/licenses.py

nsh 打包时会为每个应用生成外壳工程(apps/*/.nsh/rust-describe)，那里才有完整的依赖，
所以要先打过 Mac 端(会一起生成网页版)和“轻码会话”的包。有的库发布时没有附许可原文，用 gh 到上游仓库取，要先登录 gh。
"""
import functools
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
# 应用目录、外壳工程、编译目标。
BUILDS = [
    ("mac", "rust-macos", "aarch64-apple-darwin"),
    ("mac", "rust-macos", "x86_64-apple-darwin"),
    ("desktop", "rust-macos", "aarch64-apple-darwin"),
    ("desktop", "rust-macos", "x86_64-apple-darwin"),
    ("mobile", "rust-web", "wasm32-unknown-unknown"),
    ("mobile", "rust-ios", "aarch64-apple-ios"),
    ("mobile", "rust-android", "aarch64-linux-android"),
]
NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
# 上游也没有许可文件的库，人工核对过的许可和版权声明。
CHECKED = {
    "mac 0.1.1": "作者 Jonathan Reem。上游只写明按 MIT 或 Apache-2.0 授权，没有附原文。"
                 "这里按 Apache-2.0 使用，全文见本文件里的 Apache License 2.0。",
}


def shipped(app, member, target):
    """返回这个应用在这个目标上会编进去的包。构建脚本和测试用的不算。"""
    manifest = ROOT / "apps" / app / ".nsh/rust-describe/Cargo.toml"
    if not manifest.exists():
        sys.exit(f"缺少 {manifest.relative_to(ROOT)}，先运行 scripts/package.sh")
    text = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", target, "--manifest-path", manifest],
        check=True, capture_output=True, text=True).stdout
    data = json.loads(text)
    packages = {p["id"]: p for p in data["packages"]}
    nodes = {n["id"]: n for n in data["resolve"]["nodes"]}
    start = [i for i in data["workspace_members"] if packages[i]["name"].endswith("-" + member)]
    if len(start) != 1:
        sys.exit(f"{app} 的外壳工程里没有找到 {member}")
    seen, queue = set(), start
    while queue:
        current = queue.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                queue.append(dep["pkg"])
    # 没有来源的是本项目自己的代码。
    return [packages[i] for i in seen if packages[i]["source"]]


def texts(package):
    """返回包里带的许可文件的内容。"""
    folder = pathlib.Path(package["manifest_path"]).parent
    files = {f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(NAMES)}
    if package.get("license_file"):
        files.add((folder / package["license_file"]).resolve())
    return [f.read_text(encoding="utf-8", errors="replace").strip() for f in sorted(files)]


def github(path):
    """用 gh 读 GitHub 接口的原始内容。"""
    return subprocess.run(
        ["gh", "api", path, "-H", "Accept: application/vnd.github.raw+json"],
        check=True, capture_output=True, text=True).stdout


@functools.cache
def upstream(repository, commit, folder):
    """返回上游仓库在这个提交里的许可原文。先看包自己的目录，再看仓库根目录。"""
    for place in dict.fromkeys([folder, ""]):
        contents = f"repos/{repository}/contents/{place}".rstrip("/")
        files = json.loads(github(f"{contents}?ref={commit}"))
        names = [f["name"] for f in files if f["type"] == "file" and f["name"].upper().startswith(NAMES)]
        if names:
            return [github(f"{contents}/{name}?ref={commit}").strip() for name in sorted(names)]
    return []


def missing(package):
    """包里没有附许可原文时，按发布这一版时的提交从上游取。取不到就报错，不自己编版权声明。"""
    name = f"{package['name']} {package['version']}"
    if name in CHECKED:
        return [CHECKED[name]]
    match = re.match(r"https://github\.com/([^/]+/[^/#?]+)", package.get("repository") or "")
    info = pathlib.Path(package["manifest_path"]).parent / ".cargo_vcs_info.json"
    if match and info.exists():
        source = json.loads(info.read_text())
        found = upstream(match[1].removesuffix(".git"), source["git"]["sha1"], source.get("path_in_vcs", ""))
        if found:
            return found
    sys.exit(f"{name} 没有许可原文，上游也没有找到，要手动核对后写进 CHECKED")


def main():
    packages = {(p["name"], p["version"]): p for build in BUILDS for p in shipped(*build)}
    print("轻码用到的 Rust 库\n\n下面列出名称、版本、许可和出处，后面是许可原文，内容相同的合并在一起。\n")
    found = {key: texts(package) for key, package in packages.items()}
    by_text = {}
    for key in sorted(packages):
        package = packages[key]
        where = package.get("repository") or f"https://crates.io/crates/{key[0]}"
        note = "" if found[key] else "，包里没有附许可原文，下面的取自上游仓库"
        if f"{key[0]} {key[1]}" in CHECKED:
            note = "，没有许可原文，下面是人工核对的说明"
        print(f"- {key[0]} {key[1]}：{package.get('license') or '见许可原文'}，{where}{note}")
        for text in found[key] or missing(package):
            by_text.setdefault(text, []).append(f"{key[0]} {key[1]}")
    for text, users in by_text.items():
        print(f"\n{'=' * 80}\n适用于：{'、'.join(users)}\n{'-' * 80}\n{text}")


main()
