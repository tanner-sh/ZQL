#!/usr/bin/env pwsh
<#
.SYNOPSIS
    ZQL Windows 应用打包脚本（生成便携目录、ZIP 归档及 SHA256SUMS.txt）
.EXAMPLE
    pwsh -File scripts/package_windows.ps1
    pwsh -File scripts/package_windows.ps1 -OutDir dist/windows -Profile dist
#>
[CmdletBinding()]
param(
    [string]$Target = "",
    [string]$Profile = $(if ($env:ZQL_RELEASE_PROFILE) { $env:ZQL_RELEASE_PROFILE } else { "dist" }),
    [string]$OutDir = "dist/windows",
    [switch]$WithoutCli,
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RootDir

# 从根 Cargo.toml 的 [workspace.package] 唯一事实源读取版本号
$CargoTomlLines = Get-Content -Path (Join-Path $RootDir "Cargo.toml")
$InWorkspacePkg = $false
$Version = ""
foreach ($line in $CargoTomlLines) {
    if ($line -match '^\s*\[workspace\.package\]\s*$') {
        $InWorkspacePkg = $true
        continue
    }
    if ($line -match '^\s*\[') {
        $InWorkspacePkg = $false
        continue
    }
    if ($InWorkspacePkg -and $line -match '^\s*version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
        break
    }
}
if ([string]::IsNullOrWhiteSpace($Version)) {
    throw "无法从 Cargo.toml 解析 [workspace.package].version"
}

$ProfileOutDir = if ($Profile -eq "dev") { "debug" } else { $Profile }
$CargoTargetBase = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }

if (-not [string]::IsNullOrWhiteSpace($Target)) {
    $BinDir = Join-Path $CargoTargetBase (Join-Path $Target $ProfileOutDir)
    if ($Target -like "aarch64-*") { $ArchLabel = "arm64" }
    elseif ($Target -like "x86_64-*") { $ArchLabel = "x64" }
    else { $ArchLabel = $Target }
    $TargetArgs = @("--target", $Target)
} else {
    $BinDir = Join-Path $CargoTargetBase $ProfileOutDir
    $ProcArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
    $ArchLabel = switch ($ProcArch) {
        "x64"   { "x64" }
        "arm64" { "arm64" }
        default { $ProcArch }
    }
    $TargetArgs = @()
}

# 准备通用 JDBC Agent（优先使用 ZQL_JDBC_AGENT_JAR）
$JdbcAgentJar = if ($env:ZQL_JDBC_AGENT_JAR) {
    $env:ZQL_JDBC_AGENT_JAR
} else {
    Join-Path $RootDir "agents/jdbc-agent/target/zql-jdbc-agent.jar"
}
if (-not (Test-Path -LiteralPath $JdbcAgentJar -PathType Leaf)) {
    if (-not $env:ZQL_JDBC_AGENT_JAR -and (Get-Command javac -ErrorAction SilentlyContinue) -and (Get-Command jar -ErrorAction SilentlyContinue)) {
        Write-Host "==> 未发现通用 JDBC Agent，使用本机 JDK 17+ 自动构建..."
        $AgentSrc = Join-Path $RootDir "agents/jdbc-agent/src/main/java"
        $AgentClasses = Join-Path $RootDir "agents/jdbc-agent/target/classes"
        if (Test-Path $AgentClasses) { Remove-Item -Recurse -Force $AgentClasses }
        New-Item -ItemType Directory -Force -Path $AgentClasses | Out-Null
        $JavaFiles = @(
            "dev/zql/agent/I18n.java",
            "dev/zql/agent/JsonCodec.java",
            "dev/zql/agent/DriverLoader.java",
            "dev/zql/agent/JdbcSessionManager.java",
            "dev/zql/agent/Main.java"
        ) | ForEach-Object { Join-Path $AgentSrc $_ }
        & javac --release 17 -encoding UTF-8 -d $AgentClasses @JavaFiles
        if ($LASTEXITCODE -ne 0) { throw "javac 构建 zql-jdbc-agent 失败" }
        & jar --create --file $JdbcAgentJar --main-class dev.zql.agent.Main -C $AgentClasses .
        if ($LASTEXITCODE -ne 0) { throw "jar 打包 zql-jdbc-agent.jar 失败" }
    }
}
if (-not (Test-Path -LiteralPath $JdbcAgentJar -PathType Leaf)) {
    throw "缺少通用 JDBC Agent（$JdbcAgentJar）。请提供预构建产物或在发行环境安装 JDK 17+。"
}

Write-Host "==> ZQL Windows 打包开始：版本 $Version，架构 $ArchLabel，构建配置 $Profile"

if (-not $SkipBuild) {
    $CargoHomeDir = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME ".cargo" }
    $RemapFlags = @(
        "--remap-path-prefix=$RootDir=."
        "--remap-path-prefix=$CargoHomeDir=/cargo"
        "--remap-path-prefix=$(Join-Path $CargoHomeDir 'registry/src')=/cargo/src"
    )
    if ($HOME) {
        $RemapFlags += "--remap-path-prefix=$HOME=~"
    }

    $Sep = [char]0x1f
    $Existing = @()
    if ($env:CARGO_ENCODED_RUSTFLAGS) {
        $Existing += $env:CARGO_ENCODED_RUSTFLAGS
    } elseif ($env:RUSTFLAGS) {
        $Existing += ($env:RUSTFLAGS -split '\s+' | Where-Object { $_ })
    }
    $AllFlags = $Existing + $RemapFlags
    $OldEncoded = $env:CARGO_ENCODED_RUSTFLAGS
    $env:CARGO_ENCODED_RUSTFLAGS = ($AllFlags -join $Sep)

    try {
        Write-Host "==> 编译 zql-app（profile=$Profile，--locked）..."
        & cargo rustc --locked --profile $Profile -p zql-app --bin zql-app @TargetArgs
        if ($LASTEXITCODE -ne 0) { throw "编译 zql-app 失败" }

        if (-not $WithoutCli) {
            Write-Host "==> 独立编译 zql CLI（profile=$Profile，--locked）..."
            & cargo rustc --locked --profile $Profile -p zql-cli --bin zql @TargetArgs
            if ($LASTEXITCODE -ne 0) { throw "编译 zql-cli 失败" }
        }
    } finally {
        if ($null -eq $OldEncoded) {
            Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
        } else {
            $env:CARGO_ENCODED_RUSTFLAGS = $OldEncoded
        }
    }
}

$AppBin = Join-Path $BinDir "zql-app.exe"
$CliBin = Join-Path $BinDir "zql.exe"

if (-not (Test-Path -LiteralPath $AppBin -PathType Leaf)) {
    throw "未找到桌面二进制 $AppBin"
}
if (-not $WithoutCli -and -not (Test-Path -LiteralPath $CliBin -PathType Leaf)) {
    throw "未找到 CLI 二进制 $CliBin"
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutAbs = (Resolve-Path $OutDir).Path

$StageRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("zql-win-pkg-" + [System.Guid]::NewGuid().ToString("N"))
$BundleName = "ZQL-$Version-windows-$ArchLabel"
$BundleDir = Join-Path $StageRoot $BundleName
$AgentsDir = Join-Path $BundleDir "agents"

try {
    New-Item -ItemType Directory -Force -Path $AgentsDir | Out-Null
    Copy-Item -LiteralPath $AppBin -Destination (Join-Path $BundleDir "zql-app.exe")
    if (-not $WithoutCli) {
        Copy-Item -LiteralPath $CliBin -Destination (Join-Path $BundleDir "zql.exe")
    }
    Copy-Item -LiteralPath $JdbcAgentJar -Destination (Join-Path $AgentsDir "zql-jdbc-agent.jar")
    Copy-Item -LiteralPath (Join-Path $RootDir "LICENSE") -Destination (Join-Path $BundleDir "LICENSE")

    $ZipName = "$BundleName.zip"
    $ZipPath = Join-Path $OutAbs $ZipName
    if (Test-Path -LiteralPath $ZipPath) {
        Remove-Item -Force -LiteralPath $ZipPath
    }

    Write-Host "==> 生成 ZIP 归档：$ZipName..."
    Compress-Archive -Path $BundleDir -DestinationPath $ZipPath -CompressionLevel Optimal

    $Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $ZipPath).Hash.ToLowerInvariant()
    $SumsPath = Join-Path $OutAbs "SHA256SUMS.txt"
    "$Hash  $ZipName" | Set-Content -Path $SumsPath -Encoding Ascii

    Write-Host ""
    Write-Host "==> 打包完成，产物清单："
    Get-Item -LiteralPath $AppBin, $ZipPath | Select-Object Name, Length | Format-Table -AutoSize
    if (-not $WithoutCli) {
        Get-Item -LiteralPath $CliBin | Select-Object Name, Length | Format-Table -AutoSize
    }
    Write-Host "SHA-256 校验文件：$SumsPath"
    Get-Content -LiteralPath $SumsPath
} finally {
    if (Test-Path -LiteralPath $StageRoot) {
        Remove-Item -Recurse -Force -LiteralPath $StageRoot
    }
}
