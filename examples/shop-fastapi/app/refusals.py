"""How the API says no: a status, and {"error": why} with what the page needs
to say it in words."""

from typing import Any

from fastapi import FastAPI, Request
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from starlette.exceptions import HTTPException


class Refused(Exception):
    def __init__(self, status: int, error: str, **details: Any) -> None:
        super().__init__(error)
        self.status = status
        self.body = {"error": error, **details}


# What is wrong when a part of a request is not what its type says.
WRONG = {
    "cart_id": (404, "unknown_cart"),
    "number": (404, "unknown_order"),
    "quantity": (422, "bad_quantity"),
    "slug": (404, "unknown_product"),
    "sku": (422, "unknown_sku"),
    "code": (422, "bad_code"),
    "card": (422, "unknown_card"),
}


def refuse(request: Request, refused: Refused) -> JSONResponse:
    return JSONResponse(refused.body, refused.status)


def refuse_invalid(request: Request, invalid: RequestValidationError) -> JSONResponse:
    errors = invalid.errors()
    if any(error["type"] == "json_invalid" for error in errors):
        return JSONResponse({"error": "bad_json"}, 400)
    # Each is ("body", "delivery", "town") or the like.
    places = [error["loc"] for error in errors]
    if any("delivery" in place for place in places):
        fields = [place[2] for place in places if len(place) > 2] or ["name", "address", "town", "postcode"]
        return JSONResponse({"error": "bad_delivery", "fields": fields}, 422)
    status, error = next((WRONG[place[-1]] for place in places if place[-1] in WRONG), (422, "bad_request"))
    return JSONResponse({"error": error}, status)


def refuse_http(request: Request, exception: HTTPException) -> JSONResponse:
    error = {404: "not_found", 405: "method_not_allowed"}.get(exception.status_code, "refused")
    return JSONResponse({"error": error}, exception.status_code, exception.headers)


def refuse_broken(request: Request, exception: Exception) -> JSONResponse:
    """The server logs what went wrong."""
    return JSONResponse({"error": "internal"}, 500)


def add_refusals(app: FastAPI) -> None:
    app.exception_handler(Refused)(refuse)
    app.exception_handler(RequestValidationError)(refuse_invalid)
    app.exception_handler(HTTPException)(refuse_http)
    app.exception_handler(Exception)(refuse_broken)
