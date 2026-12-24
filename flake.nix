{
  description = "forge-gateway: capability links, a git and API front, bundles and MCP tools for a private Forgejo";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAll (pkgs: rec {
        # Unit tests only; quick to build.
        forge-gateway = pkgs.callPackage ./nix/package.nix { };
        default = forge-gateway;
      });

      overlays.default = final: _prev: {
        forge-gateway = final.callPackage ./nix/package.nix { };
      };

      nixosModules = rec {
        forge-gateway = ./nix/module.nix;
        default = forge-gateway;
      };

      checks = forAll (pkgs: {
        # The same package with the end-to-end suite: starts a real Forgejo
        # in the build sandbox and drives it with git and fj.
        e2e = pkgs.callPackage ./nix/package.nix { withE2eTests = true; };
        # And against the LTS release, which is what services.forgejo uses by default.
        e2e-lts = pkgs.callPackage ./nix/package.nix {
          withE2eTests = true;
          forgejo = pkgs.forgejo-lts;
        };
        # Boots a NixOS VM with Forgejo and the module, provisions a bot and
        # pushes through a minted link.
        nixos = pkgs.callPackage ./nix/vm-test.nix { module = self.nixosModules.default; };
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [
            cargo
            rustc
            clippy
            rustfmt
            git
            forgejo
            forgejo-cli
          ];
          FORGEJO_BIN = "${pkgs.forgejo}/bin/forgejo";
          FJ_BIN = "${pkgs.forgejo-cli}/bin/fj";
        };
      });
    };
}
