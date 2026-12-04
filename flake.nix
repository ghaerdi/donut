{
  description = "vice-donut — a particle donut on GPUI";

  # Pin nixpkgs to the host's revision: the devShell's glibc must be at least as
  # new as the one the system Vulkan/EGL drivers were built against, or the
  # wgpu loader cannot dlopen them and the window never gets a surface.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/c555305170f8bdcc9d420912c04cdf3d6d61d08c";

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      # GPUI resolves font families exactly (it does not follow fontconfig
      # aliases), so the HUD names "DejaVu Sans Mono" and the shell provides it.
      fontsConf = pkgs.makeFontsConf { fontDirectories = [ pkgs.dejavu_fonts ]; };
      nativeDeps = with pkgs; [
        rustc
        cargo
        clippy
        rustfmt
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
        # Headless capture: Xvfb owns the display, ImageMagick grabs the window.
        xvfb
        imagemagick
        xwininfo
      ];
    in {
      devShells.${system}.default = pkgs.mkShell {
        buildInputs = nativeDeps;
        shellHook = ''
          export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath nativeDeps}:/run/opengl-driver/lib''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
          export FONTCONFIG_FILE="${fontsConf}"
          export CARGO_TARGET_DIR="$PWD/target"
        '';
      };
    };
}
