# MippRs

Makes DDS textures smaller or adds missing mips. Existing mips stay byte for byte identical with one exception.
Adding mips to BC2 converts the file to BC3 and re-encodes only the alpha of existing blocks.

See [the backend spec](docs/backend.md) for the library and the check and quality examples.
