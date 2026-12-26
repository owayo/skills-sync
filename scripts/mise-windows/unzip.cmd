@echo off
rem mise-action が使う unzip ARCHIVE -d DIRECTORY 形式だけを扱う。
if "%~1"=="" exit /b 2
if not "%~2"=="-d" exit /b 2
if "%~3"=="" exit /b 2
if not "%~4"=="" exit /b 2
if not exist "%~3\" mkdir "%~3" || exit /b 1
"%SystemRoot%\System32\tar.exe" -xf "%~1" -C "%~3"
exit /b %errorlevel%
