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

# 仓库根目录带着「低完整性」默认标签时（沙箱/受限 ACL 留下的，见 PLAN 第十七轮），
# 直接 Copy-Item 进去的文件会继承成 Low，进程也就跑在 Low —— 写不进 %LOCALAPPDATA%
# （Medium），日志、配置、钩子 DLL 全静默失败，看起来「进程起来了」其实什么都没生效。
# 同一个卷内的 Move（改名）不重新应用继承，标签跟着文件走，所以在 target\release
# （Medium）里复制好再改名过去。备份同理，否则以后从 .backup 恢复出来仍是 Low。
function Place-Medium($src, $dst) {
    # 中转必须与目标同卷（Move 才不会退化成复制、把 Medium 标签丢掉），
    # 又不能在 D:\Codes 下（整棵树继承 Low）。所以用「仓库所在盘的根」下建一个中转目录：
    # 盘根是 Medium，从小到大的复制/改名都不重新应用继承，标签跟着文件走。
    # 以前中转放 target\release，工具会话重建 target 后那里也成了 Low，部署直接失败；
    # 放 %TEMP% 是另一块盘，Move 跨卷等于复制，又被仓库根的 Low 盖回去。
    $qualifier = Split-Path -Qualifier $root
    $stageDir = "$qualifier\input-tip-ng-stage"
    New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
    $stage = Join-Path $stageDir ('.stage-' + [guid]::NewGuid().ToString('N') + '.exe')
    Copy-Item $src $stage -Force
    $label = (icacls $stage 2>$null | Out-String)
    if ($label -match 'Low Mandatory') { Fail "中转文件也是低完整性：$stage（$stageDir 被污染了？）" }
    if (Test-Path $dst) { Remove-Item $dst -Force -Confirm:$false }
    Move-Item $stage $dst
    if (-not (Test-Path $dst)) { Fail "改名失败：$dst" }

    # 中转目录用完就收：它在仓库外（盘根），留着就是一个长期存在、没人记得来历的空目录。
    # 只删「空目录」这一步不做递归 —— 万一 .stage-* 没搬走（Move 失败），这里会静默跳过，
    # 文件留在原地便于照着报错排查，而不是被一起删掉。
    Remove-Item $stageDir -Force -ErrorAction SilentlyContinue
}

Push-Location $root
try {
    Write-Host '== 1/6 构建 =='
    cargo build --release
    if ($LASTEXITCODE -ne 0) { Fail 'cargo build 失败' }
    if (-not (Test-Path $built)) { Fail "没有产物：$built" }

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
        # 走中转再改名：直接复制进 .backup 会继承仓库根的低完整性标签，将来恢复回来仍是 Low
        Place-Medium $exe (Join-Path $backupDir "input-tip-ng-$stamp.exe")
    }
    Get-ChildItem $backupDir -Filter 'input-tip-ng-*.exe' |
        Sort-Object LastWriteTime -Descending |
        Select-Object -Skip 5 |
        Remove-Item -Force -Confirm:$false

    Write-Host '== 4/6 部署 =='
    Place-Medium $built $exe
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
