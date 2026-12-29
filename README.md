<h1 align="center">Bwliss Greeter</h1>
<p align="center">Animated greetd login screen for Bwliss and KitWM.</p>

<p align="center">
  <a href="https://github.com/bwliss/bwliss-greeter/blob/main/Cargo.toml">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/version-v0.1.0.svg?variant=secondary&size=sm&mode=dark&logo=git">
      <img alt="Version" src="https://shieldcn.dev/badge/version-v0.1.0.svg?variant=secondary&size=sm&mode=light&logo=git">
    </picture>
  </a>
  <a href="https://github.com/bwliss/bwliss/actions/workflows/nightly.yml">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/github/bwliss/bwliss/ci.svg?workflow=nightly.yml&branch=main&variant=secondary&size=sm&mode=dark">
      <img alt="Nightly Releases" src="https://shieldcn.dev/github/bwliss/bwliss/ci.svg?workflow=nightly.yml&branch=main&variant=secondary&size=sm&mode=light">
    </picture>
  </a>
  <a href="LICENSE">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://shieldcn.dev/badge/license-MPL--2.0.svg?variant=secondary&size=sm&mode=dark&logo=lu:scale">
      <img alt="License" src="https://shieldcn.dev/badge/license-MPL--2.0.svg?variant=secondary&size=sm&mode=light&logo=lu:scale">
    </picture>
  </a>
</p>

## Usage

Configure `/etc/greetd/config.toml` using `config/greetd.toml`:

```toml
[terminal]
vt = 1

[default_session]
command = "kitwm --no-embedded-shell --no-lazy-xwayland -s bwliss-greeter -c 'bwliss-greeter'"
user = "greeter"
```

Run `bwliss-greeter --preview` inside a nested KitWM window to preview animations without greetd.

## Features

- Derived from the Bwliss lockscreen visual language and motion curves
- Shared `libglint` morphing password input (`auth_field`) and expressive auth widgets (`auth_widgets`)
- User switcher chips, Wayland/X11 session picker menu, Caps Lock badge, and confirm-morph power bar
- Ambient morphing Material 3 Expressive backdrop shapes and rotating avatar ring

<p align="center">made with ♡ by <a href="https://github.com/buwryme">buwryme</a></p>
<p align="center">for inquiries, contact hello@buwryy.net</p>
