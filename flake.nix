{
  description = "Nyx Greeter development shell (GTK 4, gtk4-layer-shell, Rust)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

  outputs = { nixpkgs, ... }:
    let
      forAllSystems = f: nixpkgs.lib.genAttrs [ "x86_64-linux" ] (system: f nixpkgs.legacyPackages.${system});
    in {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          # pkg-config finds GTK and gtk4-layer-shell through buildInputs.
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.gtk4 pkgs.gtk4-layer-shell ];
          packages = [ pkgs.cargo pkgs.rustc pkgs.gcc pkgs.librsvg ];
        };
      });
    };
}
