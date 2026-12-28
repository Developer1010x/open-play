# docker/ci

The CI build image, so that a job does not spend its first minutes in apt. Built by `.github/workflows/ci-image.yml`; `.devcontainer/devcontainer.json` names the same image.

| File | What it holds |
|---|---|
| `Dockerfile` | Ubuntu with the packages from the two lists below, a check that the `nice` and `webrtcbin` GStreamer plugins are present, and Rust (stable plus the MSRV toolchain). The build context must be the repository root. |
| `packages.txt` | The Linux packages CI needs, one apt package per line: `-dev` packages to compile against and the runtime plugins the tests load. Its header says `.github/actions/linux-deps/action.yml` still carries its own copy and both must change together. |
| `extra-packages.txt` | Packages the image needs on top of `packages.txt` because a GitHub-hosted runner already has them. |

Build it from the repository root:

```sh
docker build -t open-play-ci -f docker/ci/Dockerfile .
```

Whether CI uses the image is covered in [`docs/ci-image-switch.md`](../../docs/ci-image-switch.md).

See [../README.md](../README.md).
