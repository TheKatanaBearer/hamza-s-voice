@echo off
rem  hamza.cmd           turn Hamza on in the background
rem  hamza.cmd --window  show the conversation in a window (quit the background one first)
rem  hamza.cmd --text    type instead of talking
rem  hamza.cmd voices    hear every voice and pick one
rem  hamza.cmd autostart on|off   start with Windows, or stop doing so
cd /d "%~dp0"
if "%~1"=="" (start "" "bin\hamzaw.exe" --background --hello & exit /b)
title Hamza
"bin\hamza.exe" %*
pause
