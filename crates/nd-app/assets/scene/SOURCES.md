# land.r8

The coastlines on the globe: 512 x 256 pixels, one byte each, equirectangular, north at the top,
180 degrees west at the left. 128 is the coast, more is land, less is water; one step is 1/26 of a
pixel of distance, so the shader can draw a sharp edge at any size.

Made from the 1:50m land polygons of [Natural Earth](https://www.naturalearthdata.com), which are in
the [public domain](https://www.naturalearthdata.com/about/terms-of-use/). No attribution is
required; this note is here so the origin is known.
