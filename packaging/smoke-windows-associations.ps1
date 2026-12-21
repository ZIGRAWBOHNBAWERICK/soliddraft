# Installs the built MSI, checks that Windows opens .dwprt parts and .dwdrw drawings with the
# installed SolidDraft, uninstalls it and checks that both associations are gone.
param([Parameter(Mandatory)][string]$Msi, [Parameter(Mandatory)][string]$Log)
$ErrorActionPreference = 'Stop'
$extensions = 'dwprt', 'dwdrw'

Add-Type -Namespace Shell -Name Assoc -MemberDefinition @'
[DllImport("shlwapi.dll", CharSet = CharSet.Unicode)]
public static extern int AssocQueryString(int flags, int str, string assoc, string extra, System.Text.StringBuilder output, ref uint length);
'@

# What Windows starts for a file type: ASSOCSTR_EXECUTABLE (2) of its open verb.
function Opener([string]$Extension) {
    $length = [uint32]1024
    $output = [System.Text.StringBuilder]::new([int]$length)
    if ([Shell.Assoc]::AssocQueryString(0, 2, ".$Extension", 'open', $output, [ref]$length) -ne 0) { return $null }
    $output.ToString()
}

function Registered([string]$Extension) {
    Test-Path "Registry::HKEY_CLASSES_ROOT\.$Extension"
}

foreach ($extension in $extensions + 'dwasm') {
    if (Registered $extension) { throw ".$extension is registered before the install" }
}
$install = Start-Process msiexec.exe -Wait -PassThru -ArgumentList '/i', "`"$Msi`"", '/qn', '/norestart', '/l*v', "`"$Log`""
if ($install.ExitCode -ne 0) { throw "msiexec /i exited with $($install.ExitCode)" }
$product = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' | Where-Object DisplayName -eq 'SolidDraft'
if (@($product).Count -ne 1) { throw 'The install left no single SolidDraft uninstall entry' }
$exe = [IO.Path]::GetFullPath((Join-Path $product.InstallLocation 'soliddraft-app.exe'))
if (-not (Test-Path $exe)) { throw "The install has no $exe" }

$failures = @()
foreach ($extension in $extensions) {
    $progId = if (Registered $extension) { (Get-ItemProperty "Registry::HKEY_CLASSES_ROOT\.$extension").'(default)' }
    $opener = Opener $extension
    Write-Output ".$extension -> ProgId '$progId' -> opens with '$opener'"
    if ($progId -ne "SolidDraft.$extension") { $failures += ".$extension has ProgId '$progId', not SolidDraft.$extension" }
    elseif (-not $opener -or [IO.Path]::GetFullPath($opener) -ne $exe) { $failures += ".$extension opens with '$opener', not $exe" }
}
if (Registered 'dwasm') { $failures += '.dwasm is registered; assemblies open from inside the application' }

$remove = Start-Process msiexec.exe -Wait -PassThru -ArgumentList '/x', $product.PSChildName, '/qn', '/norestart'
if ($remove.ExitCode -ne 0) { $failures += "msiexec /x exited with $($remove.ExitCode)" }
foreach ($extension in $extensions) {
    if (Registered $extension) { $failures += ".$extension is still registered after the uninstall" }
    if (Test-Path "Registry::HKEY_CLASSES_ROOT\SolidDraft.$extension") { $failures += "SolidDraft.$extension is still registered after the uninstall" }
}
if (Test-Path $exe) { $failures += "The uninstall left $exe" }
if ($failures) { throw ($failures -join [Environment]::NewLine) }
Write-Output 'Both associations open the installed SolidDraft, and the uninstall removed them.'
