from flask import Flask, json
from marshmallow import ValidationError
from werkzeug.exceptions import HTTPException
from werkzeug.wrappers import Response


def init_app(app: Flask) -> None:
    app.register_error_handler(ValidationError, invalid)
    app.register_error_handler(HTTPException, http_error)


def invalid(error: ValidationError) -> tuple[dict, int]:
    return {"error": "invalid", "message": "The request is not valid.", "fields": error.normalized_messages()}, 400


def http_error(error: HTTPException) -> Response:
    # Its own answer, for its headers, such as a 405's Allow.
    answer = error.get_response()
    answer.data = json.dumps({"error": error.name, "message": error.description})
    answer.content_type = "application/json"
    return answer
