The `occt-box.igs` and `occt-sphere.igs` fixtures are unchanged copies from
`crates/catallax-import/tests/fixtures/iges/` at Catallax commit
`9aed0777184353a5f52d1b660f9d2411b97f0fc9`.

OpenCASCADE 8.0 wrote these files in solid B-rep mode. The box measures
2 by 3 by 5 mm, with volume 30 mm³. The sphere has a radius of 2 mm. Its
transform contains rounded sine and cosine values, and Catallax reads it as the
exact turn nearest to them.

`stretched-sphere.igs` is `occt-sphere.igs` with the first number of that
transform changed from 1 to 2. It stretches the sphere, so Catallax refuses it.

`two-blocks.igs` is generated from `two-blocks-5um.step` by the
`soliddraft-kernel-catallax` example `generate_import_fixture`, using Catallax
`ad826a1dc5aaa1abf7500e5ca484ff82d9aae4fb`. The bytes between its `BEGIN_IGES`
and `END_IGES` lines are the fixture. It contains two separate closed solids.
