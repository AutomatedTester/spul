from asyncio import Semaphore
from collections.abc import AsyncIterator
from typing import Annotated

from fastapi import Depends
from sqlmodel import Session, create_engine

from app.config import settings

CONNECTIONS = 15

engine = create_engine(settings.database, pool_pre_ping=True, pool_size=5, max_overflow=CONNECTIONS - 5)
turns = Semaphore(CONNECTIONS)


async def get_session() -> AsyncIterator[Session]:
    """A request that has to wait for a connection waits here. In an endpoint
    it would keep a thread meanwhile, which the requests that have the
    connections need to finish."""
    async with turns:
        with Session(engine) as session:
            yield session


SessionDep = Annotated[Session, Depends(get_session)]
