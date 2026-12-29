from flask import Blueprint, abort, current_app, request, url_for
from sqlalchemy import func, select, update
from sqlalchemy.exc import IntegrityError

from .carrier import CarrierUnavailable
from .extensions import db
from .models import MAX_INT, Return, Status
from .schemas import ReturnQuerySchema, ReturnSchema

bp = Blueprint("returns", __name__, url_prefix="/returns")
schema = ReturnSchema()


def find(id: int) -> Return:
    # No return has an id past what its column holds, and Postgres refuses to look for one.
    found = db.session.get(Return, id) if id <= MAX_INT else None
    if found is None:
        abort(404, f"There is no return {id}.")
    return found


def label(booked: Return) -> None:
    """Has the carrier book a label, and stores it."""
    id, email, pieces = booked.id, booked.email, sum(item.quantity for item in booked.items)
    # Gives the connection back while the carrier is asked.
    db.session.commit()
    url = current_app.extensions["carrier"].book_label(f"return-{id}", email, pieces)
    db.session.execute(
        update(Return)
        .where(Return.id == id, Return.status == Status.LABEL_PENDING)
        .values(label_url=url, status=Status.AWAITING_PARCEL)
    )
    db.session.commit()


@bp.post("")
def create() -> tuple[dict, int, dict]:
    created = schema.load(request.get_json())
    db.session.add(created)
    try:
        db.session.commit()
    except IntegrityError:
        db.session.rollback()
        abort(409, f"Order {created.order} already has a return under way.")
    try:
        label(created)
    except CarrierUnavailable as error:
        # The customer's return stands: a label can be asked for later.
        current_app.logger.warning("%s", error)
    return schema.dump(created), 201, {"location": url_for(".show", id=created.id)}


@bp.get("")
def index() -> dict:
    query = select(Return).order_by(Return.id.desc()).limit(100)
    if (order := ReturnQuerySchema().load(request.args)["order"]) is not None:
        query = query.where(Return.order == order)
    return {"returns": schema.dump(db.session.scalars(query), many=True)}


@bp.get("/<int:id>")
def show(id: int) -> dict:
    return schema.dump(find(id))


@bp.post("/<int:id>/label")
def book(id: int) -> dict:
    found = find(id)
    if found.status is Status.LABEL_PENDING:
        try:
            label(found)
        except CarrierUnavailable as error:
            current_app.logger.warning("%s", error)
            abort(502, "The carrier cannot book a label now. Try again later.")
    return schema.dump(found)


@bp.post("/<int:id>/received")
def receive(id: int) -> dict:
    found = find(id)
    received = db.session.execute(
        update(Return)
        .where(Return.id == id, Return.status == Status.AWAITING_PARCEL)
        .values(status=Status.RECEIVED, received_at=func.now())
    )
    db.session.commit()
    if not received.rowcount:
        abort(409, f"Return {id} is not waiting for a parcel.")
    return schema.dump(found)
