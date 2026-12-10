# 构建 → 停实例 → 备份 → 部署 → 启动
#
# 只用默认的 target/ 目录；备份统一放 .backup/，只保留最近 5 份。
# 详见 docs/build.md。
#
# 用法：
#   pwsh -File tools\build.ps1
#   pwsh -File tools\build.ps1 -NoStart

param(
    [switch]$NoStart
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root 'input-tip-ng.exe'
$built = Join-Path $root 'target\release\input-tip-ng.exe'
$backupDir = Join-Path $root '.backup'

function Fail($msg) {
    Write-Host "失败：$msg" -ForegroundColor Red
    exit 1
}

# 复制一个文件到仓库内，并确认它没有被「低完整性」标签污染。
#
# 为什么要有这道检查：仓库根曾被沙箱打上 `Mandatory Label\Low`（PLAN 第十七轮），复制进去的
# exe 会继承成 Low，启动后写不进 %LOCALAPPDATA%（Medium）——日志、配置、钩子 DLL 全静默失败，
# 看起来「进程起来了」其实什么都没生效。那时靠「盘根中转 + 同卷 Move」绕开（会在仓库外留目录）；
# 2026-12-06 用管理员 PowerShell 把整棵树改回 Medium 之后，绕行手段删了，只留这道把关。
# 万一标签又被污染：这一步会明确失败并打印修复命令，而不是部署一个写不进日志的 exe。
function Place-File($src, $dst, $what) {
    if (Test-Path $dst) { Remove-Item $dst -Force -Confirm:$false }
    Copy-Item $src $dst -Force
    if (-not (Test-Path $dst)) { Fail "$what 复制失败：$dst" }
    $label = (icacls $dst 2>$null | Out-String)
    if ($label -match 'Low Mandatory') {
        Fail "$what 是低完整性（Low），启动后写不进 %LOCALAPPDATA%：$dst`n修复：管理员 PowerShell 执行 icacls `"$root`" /setintegritylevel `"(OI)(CI)Medium`" 与 icacls `"$root`" /T /C /setintegritylevel Medium（详见 docs/build.md）"
    }
}

Push-Location $root
try {
    Write-Host '== 1/6 构建 =='
    cargo build --release
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build 失败' }
    if (-not (Test-Path $built)) { Fail "没有产物：$built" }

    # 产物比源码旧 = 这次根本没有重编。cargo 靠 mtime 判断，编辑器/工具若保留时间戳会静默跳过，
    # 结果就是「部署成功、跑的还是旧代码」—— 这种坑最难查（2026-12-10 连踩三次），宁可直接失败。
    $newest = Get-ChildItem -Path (Join-Path $root 'src'), (Join-Path $root 'hook') -Recurse -File -Filter *.rs |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($newest -and (Get-Item $built).LastWriteTime -lt $newest.LastWriteTime) {
        Fail ('产物比源码旧，这次没有重编（最新源文件：' + $newest.Name + '）。先更新源码时间戳再重跑。')
    }

    Write-Host '== 2/6 停止运行中的实例 =='
    if (Test-Path $exe) { & $exe --exit 2>$null | Out-Null }
    $waited = 0
    while ((Get-Process input-tip-ng -ErrorAction SilentlyContinue) -and $waited -lt 5000) {
        Start-Sleep -Milliseconds 250
        $waited += 250
    }
    # 还活着就强杀：exe 被占用时复制必然失败，宁可杀掉也不要留下坏构建
    Get-Process input-tip-ng -ErrorAction SilentlyContinue | Stop-Process -Force -Confirm:$false
    Start-Sleep -Milliseconds 300

    Write-Host '== 3/6 备份现有 exe =='
    New-Item -ItemType Directory -Force -Path $backupDir | Out-Null
    if (Test-Path $exe) {
        $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
        Place-File $exe (Join-Path $backupDir "input-tip-ng-$stamp.exe") '备份'
    }
    Get-ChildItem $backupDir -Filter 'input-tip-ng-*.exe' |
        Sort-Object LastWriteTime -Descending |
        Select-Object -Skip 5 |
        Remove-Item -Force -Confirm:$false

    Write-Host '== 4/6 部署 =='
    Place-File $built $exe '部署产物'
    $a = (Get-FileHash $built -Algorithm SHA256).Hash
    $b = (Get-FileHash $exe -Algorithm SHA256).Hash
    if ($a -ne $b) { Fail '复制后哈希不一致（exe 可能还被占用）' }

    Write-Host '== 5/6 检查完整性标签 =='
    $acl = icacls $exe 2>$null | Out-String
    if ($acl -match 'Low Mandatory') {
        # 到这里还低，说明改名这条路也被挡住了，别硬启动一个写不进日志的进程
        Fail "部署出来的 exe 仍是低完整性，启动后写不进 %LOCALAPPDATA%。用管理员 PowerShell 跑：icacls `"$exe`" /setintegritylevel Medium"
    }
    else {
        Write-Host '标签正常（Medium）'
    }

    if ($NoStart) {
        Write-Host '== 6/6 跳过启动（-NoStart）=='
    }
    else {
        Write-Host '== 6/6 启动 =='
        Start-Process -FilePath $exe -ArgumentList '--autostart' -WorkingDirectory $root
        Start-Sleep -Milliseconds 800
        $p = Get-Process input-tip-ng -ErrorAction SilentlyContinue
        if (-not $p) { Fail '启动后没看到进程，检查 logs\app-*.log' }
        Write-Host "已启动，pid=$($p.Id)"
    }

    Write-Host '完成' -ForegroundColor Green
}
finally {
    Pop-Location
}
