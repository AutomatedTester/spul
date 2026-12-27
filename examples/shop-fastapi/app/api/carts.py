from typing import Annotated

from fastapi import APIRouter, Path
from sqlmodel import Session, select

from app import pricing
from app.api.customers import current_customer
from app.api.orders import read_order
from app.carts import discount_of, get_cart, open_cart, place_order
from app.db import SessionDep
from app.models import MOST_OF_ONE, Cart, CartItem, Product
from app.refusals import Refused
from app.schemas import AddItem, CartRead, Checkout, Id, OneCart, OneOrder, SetQuantity, UseCode, Word

router = APIRouter(prefix="/carts", tags=["carts"])


def read_cart(session: Session, cart: Cart) -> OneCart:
    assert cart.id is not None
    discount = refused = None
    try:
        discount = discount_of(session, cart, cart.code)
    except Refused as refusal:
        # It did when it was applied, but too little is left for it now.
        refused = refusal.body
    return OneCart(
        cart=CartRead(id=cart.id, code=cart.code, code_refused=refused, quote=pricing.quote(cart.items, discount))
    )


def saved(session: Session, cart: Cart) -> OneCart:
    session.commit()
    return read_cart(session, cart)


def put(session: Session, cart: Cart, sku: str, quantity: int, *, add: bool) -> None:
    """Sets how many the cart holds of a product, or adds to them."""
    product = session.exec(select(Product).where(Product.sku == sku)).first()
    if not product:
        raise Refused(422, "unknown_sku", sku=sku)
    item = next((item for item in cart.items if item.product_id == product.id), None)
    if item and add:
        quantity += item.quantity
    if quantity > MOST_OF_ONE:
        raise Refused(422, "bad_quantity")
    if item:
        item.quantity = quantity
    else:
        cart.items.append(CartItem(product=product, quantity=quantity))


@router.post("", status_code=201)
def start(session: SessionDep) -> OneCart:
    cart = Cart()
    session.add(cart)
    return saved(session, cart)


@router.get("/{cart_id}")
def cart(cart_id: Id, session: SessionDep) -> OneCart:
    return read_cart(session, get_cart(session, cart_id))


@router.post("/{cart_id}/items")
def add_item(body: AddItem, cart_id: Id, session: SessionDep) -> OneCart:
    cart = open_cart(session, cart_id)
    put(session, cart, body.sku, body.quantity, add=True)
    return saved(session, cart)


@router.put("/{cart_id}/items/{sku}")
def set_quantity(sku: Annotated[Word, Path()], body: SetQuantity, cart_id: Id, session: SessionDep) -> OneCart:
    cart = open_cart(session, cart_id)
    if body.quantity:
        put(session, cart, sku, body.quantity, add=False)
    else:
        cart.items = [item for item in cart.items if item.product.sku != sku]
    return saved(session, cart)


@router.put("/{cart_id}/code")
def use_code(body: UseCode, cart_id: Id, session: SessionDep) -> OneCart:
    cart = open_cart(session, cart_id)
    # One that gives nothing is refused, and the cart keeps the one it had.
    discount_of(session, cart, body.code)
    cart.code = body.code
    return saved(session, cart)


@router.delete("/{cart_id}/code")
def remove_code(cart_id: Id, session: SessionDep) -> OneCart:
    cart = open_cart(session, cart_id)
    cart.code = None
    return saved(session, cart)


@router.post("/{cart_id}/checkout", status_code=201)
def checkout(body: Checkout, cart_id: Id, session: SessionDep) -> OneOrder:
    cart = open_cart(session, cart_id)
    order = place_order(session, cart, current_customer(session), body.card, body.delivery)
    session.commit()
    return OneOrder(order=read_order(order))
