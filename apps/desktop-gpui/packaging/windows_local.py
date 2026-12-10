"""Bundle the local desktop with its app-local Windows x64 dependencies."""

import argparse
import hashlib
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[3]
PACKAGING = Path(__file__).resolve().parent


def require_windows_x64(path: Path):
    with path.open('rb') as file:
        header = file.read(64)
        if len(header) != 64 or header[:2] != b'MZ':
            raise ValueError(f'Not a Windows PE executable: {path}')
        file.seek(struct.unpack_from('<I', header, 60)[0])
        signature = file.read(6)
        if signature != b'PE\0\0\x64\x86':
            raise ValueError(f'Expected a Windows x64 PE executable: {path}')


def package(binary: Path, crt_dir: Path, output_dir: Path):
    require_windows_x64(binary)
    for name in ('vcruntime140.dll', 'vcruntime140_1.dll', 'msvcp140.dll'):
        if not (crt_dir / name).is_file():
            raise ValueError(f'Missing Visual C++ x64 runtime: {crt_dir / name}')
    output_dir.mkdir(parents=True, exist_ok=True)
    archive_path = output_dir / 'Personallog-windows-x64.zip'
    with tempfile.TemporaryDirectory(prefix='personallog-windows-') as temporary:
        staging = Path(temporary) / 'Personallog'
        staging.mkdir()
        shutil.copy2(binary, staging / 'Personallog.exe')
        for source in sorted([*binary.parent.glob('*.dll'), *crt_dir.glob('*.dll')]):
            require_windows_x64(source)
            destination = staging / source.name
            if destination.exists() and destination.read_bytes() != source.read_bytes():
                raise ValueError(f'Conflicting runtime libraries: {source.name}')
            shutil.copy2(source, destination)
        for license_file in crt_dir.glob('*.txt'):
            shutil.copy2(license_file, staging / f'Microsoft-{license_file.name}')
        shutil.copy2(ROOT / 'LICENSE', staging / 'LICENSE.txt')
        shutil.copy2(ROOT / 'crates/cloudsync/vendor/cloudsync/LICENSE', staging / 'sqlite-sync-LICENSE.txt')
        icons = staging / 'icons'
        icons.mkdir()
        for source in sorted((PACKAGING / 'resources').glob('*/AppIcon.icns')):
            shutil.copy2(source, icons / f'{source.parent.name}.icns')
        shutil.copy2(PACKAGING / 'icons/stable/icon.icns', icons / 'stable.icns')
        shutil.copytree(PACKAGING / 'resources/notification-icons', staging / 'notification-icons')
        (staging / 'README.txt').write_text(
            'Personallog local edition - Windows x64\n\n'
            'Extract the whole ZIP to a writable folder, then open Personallog.exe.\n'
            'Keep the DLLs beside the EXE. No Python, Rust or Anarlog account is needed.\n'
            'Requires Windows 10/11 x64 and DirectX 11 graphics.\n\n'
            'Local data: %USERPROFILE%\\.anarlog-gpui-sandbox\\\n'
            'Use Personallog.exe --profile "D:\\My Notes" to select another local folder.\n'
            'Back up the complete profile folder while the app is closed.\n'
            'Configure model providers in Settings. Remote providers receive the audio/text\n'
            'you ask them to process; use on-device engines or local endpoints for offline AI.\n'
            'Updates are manual. This build does not install upstream Anarlog updates.\n\n'
            '解压整个 ZIP 后双击 Personallog.exe，保留旁边的 DLL 文件。\n'
            '无需安装 Python、Rust，也无需 Anarlog 账号。模型 API 在设置中配置。\n',
            encoding='utf-8',
        )
        files = {
            str(path.relative_to(staging)).replace('\\', '/'): hashlib.sha256(path.read_bytes()).hexdigest()
            for path in sorted(staging.rglob('*')) if path.is_file()
        }
        commit = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, text=True).strip()
        (staging / 'manifest.json').write_text(
            json.dumps({'commit': commit, 'target': 'x86_64-pc-windows-msvc', 'files': files}, indent=2),
            encoding='utf-8',
        )
        with zipfile.ZipFile(archive_path, 'w', compression=zipfile.ZIP_DEFLATED) as archive:
            for path in sorted(staging.rglob('*')):
                if path.is_file():
                    archive.write(path, path.relative_to(staging.parent))
    checksum = hashlib.sha256(archive_path.read_bytes()).hexdigest()
    archive_path.with_suffix('.zip.sha256').write_text(f'{checksum}  {archive_path.name}\n', encoding='ascii')
    print(archive_path)
    return archive_path


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--crt-dir', type=Path, required=True)
    parser.add_argument('--output-dir', type=Path, required=True)
    args = parser.parse_args()
    package(args.binary, args.crt_dir, args.output_dir)
