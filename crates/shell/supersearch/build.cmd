@echo off
setlocal
cd /d "%~dp0"
set "fx=%SystemRoot%\Microsoft.NET\Framework64\v4.0.30319"
set "meta=%SystemRoot%\System32\WinMetadata"
set "out=%~1"
if not defined out set "out=Smooth.Search.exe"
"%fx%\csc.exe" /nologo /noconfig /nostdlib+ /langversion:5 /codepage:65001 /platform:x64 /target:winexe /optimize+ ^
 /out:"%out%" /win32icon:..\res\smooth.ico /win32manifest:..\res\smooth.manifest /resource:Window.xaml,Search.xaml ^
 /lib:"%fx%","%fx%\WPF","%meta%" /reference:mscorlib.dll,System.dll,System.Core.dll,System.Xaml.dll,WindowsBase.dll,PresentationCore.dll,PresentationFramework.dll ^
 /reference:System.Web.Extensions.dll,System.IO.Compression.dll,System.Xml.Linq.dll,System.Xml.dll,System.Runtime.dll,System.Runtime.WindowsRuntime.dll ^
 /reference:Windows.Foundation.winmd,Windows.Data.winmd,Windows.Storage.winmd Search.cs Files.cs Preview.cs
exit /b %errorlevel%
