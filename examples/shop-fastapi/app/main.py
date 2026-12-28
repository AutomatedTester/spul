from fastapi import APIRouter, FastAPI, Request, Response
from sqlmodel import select
from starlette.middleware.base import RequestResponseEndpoint

from app.api import carts, customers, orders, products
from app.config import settings
from app.db import SessionDep
from app.refusals import Refused, add_refusals

app = FastAPI(title="Slow Morning Coffee", openapi_url="/api/openapi.json", docs_url="/api/docs", redoc_url=None)
add_refusals(app)


@app.middleware("http")
async def say_what_to_keep(request: Request, call_next: RequestResponseEndpoint) -> Response:
    """A page names the files of its own build, whose names have their hash."""
    response = await call_next(request)
    if response.headers.get("Content-Type", "").startswith("text/html"):
        response.headers["Cache-Control"] = "no-cache"
    elif request.url.path.startswith("/assets/") and response.status_code == 200:
        response.headers["Cache-Control"] = "public, max-age=31536000, immutable"
    return response


api = APIRouter(prefix="/api")
for module in (products, customers, carts, orders):
    api.include_router(module.router)


@api.api_route("/{path:path}", methods=["GET", "POST", "PUT", "DELETE"], include_in_schema=False)
def not_found(path: str) -> None:
    """Here, or the pages below would answer for it."""
    raise Refused(404, "not_found")


app.include_router(api)


@app.get("/healthz", include_in_schema=False)
def health(session: SessionDep) -> dict[str, bool]:
    session.exec(select(1)).one()
    return {"ok": True}


# The React build. It has a page for any address, and says when there is nothing at it.
app.frontend("/", directory=settings.web_dir, fallback="index.html")
