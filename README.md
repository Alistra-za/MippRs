# MippRs

MippRs is a Windows app for making mipmaps and resizing textures in Skyrim SE and AE mods.
You can set up your folders and rules now. **This version cannot change textures yet.**

Run `mipprs.exe` on its own, outside Mod Organizer 2. Choose the folder with
`ModOrganizer.ini` and pick a profile. MippRs saves your settings in `mippr.toml` beside the program.

Under **Mips**, choose **Fast**, **Default** or **Max** for encoding quality.
*Make mipmaps* starts at Fast. Resize presets keep your choice because dropping mips needs no encoding.

The Rust library re-exports Tessalith’s DDS mip tools at `fdecb5a11`.
Resize a texture, add missing mips or rebuild everything below the top mip.
Every edit preserves kept mips byte for byte. DXT3 stays DXT3.

See [alpha handling and examples](docs/backend.md).
