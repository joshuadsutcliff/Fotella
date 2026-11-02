@echo off
rem Capability probe on sigmaGAMING bare metal, 2026-11-01. Usage: run-probe.cmd LOGNAME
cd /d C:\fotella-probe
echo session=%SESSIONNAME% user=%USERNAME% computer=%COMPUTERNAME% > %1
fotella-probe.exe --exact --nocapture --test-threads=1 capabilities::tests::the_aggregated_set_leaves_nothing_not_probed >> %1 2>&1
echo exit=%ERRORLEVEL% >> %1
