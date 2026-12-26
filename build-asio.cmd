@echo off
rem Builds Tutti with ASIO into target-asio\release.
rem Needs: MSVC build tools, libclang (pip install libclang) and the Steinberg
rem ASIO SDK unpacked in D:\tools\asio_sdk (not redistributable: keep it out of git).
call "C:\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul || exit /b 1
for /f "delims=" %%i in ('python -c "import clang,os;print(os.path.join(os.path.dirname(clang.__file__),'native'))"') do set LIBCLANG_PATH=%%i
set CPAL_ASIO_DIR=D:\tools\asio_sdk
rem The SDK includes its own headers from its root; asio-sys does not add it.
set CL=/ID:\tools\asio_sdk
set BINDGEN_EXTRA_CLANG_ARGS=-ID:/tools/asio_sdk -D_ALLOW_COMPILER_AND_STL_VERSION_MISMATCH
set CARGO_TARGET_DIR=%~dp0target-asio
cd /d "%~dp0"
cargo build --release -p tutti --features asio
