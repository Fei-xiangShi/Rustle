{ lib, stdenv, cargo, rustc, pkg-config, cmake, makeWrapper,
  alsa-lib, udev, wayland, libxkbcommon, libX11, libXcursor, libXi,
  libXrandr, libGL, vulkan-loader, libxcb }:
stdenv.mkDerivation {
  pname = "rustle";
  version = "@VERSION@";
  src = ./rustle-@VERSION@.tar.gz;
  nativeBuildInputs = [ cargo rustc pkg-config cmake makeWrapper ];
  dontUseCmakeConfigure = true;
  buildInputs = lib.optionals stdenv.hostPlatform.isLinux [ alsa-lib udev wayland libxkbcommon ];
  buildPhase = ''
    runHook preBuild
    export CARGO_HOME="$TMPDIR/cargo"
    cargo rustc --frozen --release -p rustle --bin rustle ${lib.optionalString stdenv.hostPlatform.isDarwin "-- -l framework=MediaPlayer"}
    runHook postBuild
  '';
  installPhase = ''
    runHook preInstall
    ${lib.optionalString stdenv.hostPlatform.isDarwin ''
      mkdir -p "$out/bin"
      cp target/release/rustle "$out/bin/"
    ''}
    ${lib.optionalString stdenv.hostPlatform.isLinux ''
      sh packaging/linux/install.sh "$out"
      wrapProgram "$out/bin/rustle" --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath [
        wayland libxkbcommon libX11 libXcursor libXi libXrandr libGL vulkan-loader libxcb
      ]}
    ''}
    runHook postInstall
  '';
  meta = {
    description = "Native music player for local libraries and NetEase Cloud Music";
    homepage = "@HOME@";
    license = lib.licenses.agpl3Plus;
    mainProgram = "rustle";
    platforms = [ "x86_64-linux" "aarch64-darwin" "x86_64-darwin" ];
  };
}
