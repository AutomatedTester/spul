from alembic import context
from sqlmodel import SQLModel

import app.models  # noqa: F401
from app.db import engine


def ours(name: str | None, kind: str, parents: object) -> bool:
    """The job queue looks after its own tables."""
    return kind != "table" or name in SQLModel.metadata.tables


with engine.connect() as connection:
    context.configure(
        connection=connection,
        target_metadata=SQLModel.metadata,
        include_name=ours,
        transaction_per_migration=True,
    )
    with context.begin_transaction():
        context.run_migrations()
