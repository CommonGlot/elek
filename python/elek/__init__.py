"""elek: fast main-text extraction from web pages, for every language."""

from ._elek import __version__, blocks, extract, extract_batch, extract_warc, features

__all__ = ["extract", "extract_batch", "extract_warc", "blocks", "features", "__version__"]
