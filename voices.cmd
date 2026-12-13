@echo off
title Choose a voice
cd /d "%~dp0"
".venv\Scripts\python.exe" speak.py --voices
pause
