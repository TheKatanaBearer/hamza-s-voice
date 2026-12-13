@echo off
rem  start.cmd           turn Hamza on in the background
rem  start.cmd --window  show the conversation in a window (quit the background one first)
rem  start.cmd --text    type instead of talking
cd /d "%~dp0"
if "%~1"=="" (start "" ".venv\Scripts\pythonw.exe" assistant.py --background --hello & exit /b)
title Hamza
".venv\Scripts\python.exe" assistant.py %*
pause
