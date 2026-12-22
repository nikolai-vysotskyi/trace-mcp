"""Model definitions."""
import os.path as osp
from typing import TYPE_CHECKING, Optional

if TYPE_CHECKING:
    from myapp.services import AuthService

DEFAULT_LIMIT = 25
_internal_cache = {}


class BaseModel:
    pass


class User(BaseModel):
    """A user record."""

    __slots__ = ("id", "name")
    MAX_NAME = 80
    owner: Optional["User"] = None

    class Meta:
        table_name = "users"

    def __init__(self, name: str, email: Optional[str] = None):
        self.name = name
        self.email = email

    @property
    def display_name(self) -> str:
        """Display label."""
        return self.name

    @display_name.setter
    def display_name(self, value: str):
        self.name = value

    def save(self) -> bool:
        self.normalize()
        return True


def helper(value: User) -> Optional[User]:
    user = User("x")
    user.save()
    getattr(user, "normalize")()
    handlers = {"create": make_user, "delete": remove_user}
    handlers["create"]()
    return inner(value)


def inner(value):
    return value


async def fetch(url: str) -> dict:
    """Fetch a URL."""
    return await client.get(url)


MAX_RETRIES = 3
limit = DEFAULT_LIMIT
first, second = 1, 2

if __name__ == "__main__":
    helper(None)
