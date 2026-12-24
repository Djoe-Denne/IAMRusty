"""Bake a seamless cosmic-web material from two layers of compressed dust."""
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter


def interpolate(tile, x, y):
    """Bilinear sampling with periodic boundaries for a scalar or vector tile."""
    n = len(tile)
    u, v = (x % 1) * n, (y % 1) * n
    i, j = u.astype(np.int32), v.astype(np.int32)
    a, b = u - i, v - j
    if tile.ndim == 3:
        a, b = a[..., None], b[..., None]
    return ((tile[j % n, i % n] * (1 - a) + tile[j % n, (i + 1) % n] * a) * (1 - b)
            + (tile[(j + 1) % n, i % n] * (1 - a) + tile[(j + 1) % n, (i + 1) % n] * a) * b)


def potential(rng, band):
    n = 256
    wave = np.fft.fftfreq(n, 1 / n)
    ky, kx = np.meshgrid(wave, wave, indexing="ij")
    k2 = kx**2 + ky**2
    spectrum = np.fft.fft2(rng.normal(size=(n, n))) * np.exp(-k2 / (2 * band**2))
    dx = np.fft.ifft2(1j * kx * spectrum).real
    dy = np.fft.ifft2(1j * ky * spectrum).real
    divergence = np.fft.ifft2(-2 * np.pi * k2 * spectrum).real
    return (np.stack((dx, dy, divergence), axis=-1) / divergence.std()).astype(np.float32)


def dust_layer(x, y, bands, rng):
    # Trace the dust backwards. Convergence along the path increases its
    # density; divergence opens voids. Small folds survive inside larger ones.
    x, y = x.copy(), y.copy()
    density = np.zeros_like(x)
    for band, duration in bands:
        flow = potential(rng, band)
        steps = int(np.ceil(duration / .36))
        dt = duration / steps
        for _ in range(steps):
            velocity = interpolate(flow, x, y)
            density -= velocity[..., 2] * dt
            x -= velocity[..., 0] * dt
            y -= velocity[..., 1] * dt
    return np.logaddexp(0, density)


def bake(size=1536):
    rng = np.random.default_rng(30017)
    y, x = np.indices((size, size), dtype=np.float32) / size

    def turbulence():
        return sum(amplitude * interpolate(rng.normal(size=(n, n)), x, y)
                   for n, amplitude in ((8, .011), (21, .006), (50, .0028), (108, .0014), (246, .0007)))

    u, v = (x + turbulence()).astype(np.float32), (y + turbulence()).astype(np.float32)
    broad = dust_layer(u, v, [(5, 1.65), (12, 1.1), (29, .72), (64, .48)], rng)
    fine = dust_layer(v, u, [(14, 1.08), (31, .87), (65, .64), (102, .50)], rng)
    haze = interpolate(rng.uniform(0, 1, (28, 28)), u, v)
    grain = rng.random(x.shape)
    mass = np.log1p(broad + .76 * fine) * (.79 + .23 * haze + .26 * grain)
    mass += .19 * haze + .10 * grain
    levels = [0, .28, .57, .88, 1.19, 1.5, 1.82, 2.26]
    colors = [(4, 4, 17), (18, 12, 43), (46, 26, 79), (82, 39, 107), (116, 51, 120),
              (153, 66, 122), (185, 87, 124), (222, 129, 128)]
    rgb = np.stack([np.interp(mass, levels, channel) for channel in zip(*colors)], axis=-1).astype(np.uint8)
    # The knot shader samples this real crossing; its colour temperature and
    # world address are supplied by the hierarchy, independently of this tile.
    density = Image.fromarray(rgb[:, :, 0]).filter(ImageFilter.GaussianBlur(radius=3))
    cy, cx = np.unravel_index(np.asarray(density).argmax(), mass.shape)
    return Image.fromarray(np.roll(rgb, (size // 2 - cy, size // 2 - cx), axis=(0, 1)))


if __name__ == "__main__":
    bake().save(Path(__file__).with_name("cosmic-dust.webp"), quality=90, method=6)
