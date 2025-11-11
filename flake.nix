{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/release-25.05";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    naersk = {
      url = "github:nix-community/naersk";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };
  outputs = {
    self,
    nixpkgs,
    fenix,
    naersk,
  }: let
    systemBuilder = systemConfig: let
      system = systemConfig.system;
      pkgs = nixpkgs.legacyPackages."${system}";
      target = systemConfig.rust_target;
      toolchain = with fenix.packages.${system};
        combine [
          stable.cargo
          stable.rustc
          targets.${target}.stable.rust-std
        ];
      naersk' = naersk.lib.${system}.override {
        cargo = toolchain;
        rustc = toolchain;
      };
      cc =
        if systemConfig.static
        then pkgs.pkgsStatic.stdenv.cc
        else pkgs.stdenv.cc;
    in {
      indexer = rec {
        uncompressed = naersk'.buildPackage {
          src = ./.;
          CARGO_BUILD_TARGET = target;
          TARGET_CC = "${cc}/bin/${cc.targetPrefix}cc";
          nativeBuildInputs = [cc pkgs.sqlite];
        };

        docker = pkgs.dockerTools.buildImage {
          name = "marlinorg/indexer";
          copyToRoot = pkgs.buildEnv {
            name = "image-root";
            paths = [uncompressed];
            pathsToLink = ["/bin"];
          };
          config = {
            Entrypoint = ["/bin/indexer"];
          };
        };
      };
    };
  in {
    formatter = {
      "x86_64-linux" = nixpkgs.legacyPackages."x86_64-linux".alejandra;
      "aarch64-linux" = nixpkgs.legacyPackages."aarch64-linux".alejandra;
    };
    packages = {
      "x86_64-linux" = systemBuilder {
        system = "x86_64-linux";
        rust_target = "x86_64-unknown-linux-musl";
        eif_arch = "x86_64";
        static = true;
      };
      "aarch64-linux" = systemBuilder {
        system = "aarch64-linux";
        rust_target = "aarch64-unknown-linux-musl";
        eif_arch = "aarch64";
        static = true;
      };
    };
  };
}
