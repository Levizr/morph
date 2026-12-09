# Drag Box

A Morph runtime fixture demonstrating two independently draggable, 100 × 100
boxes. Drag either box with the mouse. When it overlaps the other box, the
collision handler pushes the other box out along the axis with the smaller
overlap.

![Drag Box app showing blue and orange draggable boxes](./screenshots/screenshot-1.png)

## Build and run

From the repository root:

```sh
cd tests/runtime/useless/drag-box
../../../../target/debug/morph build --no-upx
./.morph/bin/release/drag-box
```

To build the app with runtime self-test checks enabled, add `--self-test` to
the build command and then run:

```sh
./.morph/bin/release/drag-box --morph-self-test
```
