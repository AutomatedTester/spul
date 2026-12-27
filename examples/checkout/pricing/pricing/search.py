"""Searching the catalogue: pure, so it is tested without a database."""


def matching(products, q):
    """The products with every word of `q` somewhere in their name or
    description, without regard to case, in the order they came in."""
    words = q.casefold().split()
    return [p for p in products if all(w in f"{p.name}\n{p.description}".casefold() for w in words)]
