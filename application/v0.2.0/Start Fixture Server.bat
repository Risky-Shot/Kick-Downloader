@echo off
title Kick Downloader Fixture Server
echo Starting local fixture server on http://127.0.0.1:8787
echo Keep this window open. Press Ctrl+C to stop and print the request summary.
echo.
"%~dp0serve_media.exe" media 8787
if errorlevel 1 pause
