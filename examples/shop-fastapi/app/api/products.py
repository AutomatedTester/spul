from fastapi import APIRouter
from sqlmodel import col, or_, select

from app.db import SessionDep
from app.models import Product
from app.refusals import Refused
from app.schemas import OneProduct, ProductRead, Products, Word

router = APIRouter(prefix="/products", tags=["products"])


@router.get("")
def search(session: SessionDep, q: str = "") -> Products:
    """The products with every word of `q` somewhere in their name or description."""
    query = select(Product).order_by(col(Product.id))
    for word in q.replace("\0", "").split():
        query = query.where(
            or_(
                col(Product.name).icontains(word, autoescape=True),
                col(Product.description).icontains(word, autoescape=True),
            )
        )
    return Products(products=[ProductRead.model_validate(product) for product in session.exec(query)])


@router.get("/{slug}")
def product(slug: Word, session: SessionDep) -> OneProduct:
    found = session.exec(select(Product).where(Product.slug == slug)).first()
    if not found:
        raise Refused(404, "unknown_product", slug=slug)
    return OneProduct(product=ProductRead.model_validate(found))
