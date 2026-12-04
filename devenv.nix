{ pkgs, config, ... }:
let
  fontsConf = pkgs.makeFontsConf {
    fontDirectories = [ pkgs.dejavu_fonts ];
  };
  nativeDeps = with pkgs; [
    pkg-config
    wayland
    wayland-protocols
    wayland-scanner
    libxkbcommon
    vulkan-loader
    vulkan-headers
    fontconfig
    freetype
    dejavu_fonts
    zlib
    openssl
    libGL
    libx11
    libxcb
    xvfb
    imagemagick
    xwininfo
  ];
in
{
  packages = nativeDeps;

  languages.rust = {
    enable = true;
    components = [
      "rustc"
      "cargo"
      "clippy"
      "rustfmt"
    ];
  };

  env = {
    FONTCONFIG_FILE = "${fontsConf}";
    CARGO_TARGET_DIR = "${config.devenv.root}/target";
  };

  enterShell = ''
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath nativeDeps}:/run/opengl-driver/lib''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  '';
}
