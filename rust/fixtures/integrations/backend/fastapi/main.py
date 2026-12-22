from fastapi import FastAPI
from routers.users import router as users_router
from routers.orders import router as orders_router

app = FastAPI()

app.include_router(users_router, prefix="/api/v1")
app.include_router(orders_router, prefix="/api/v1", tags=["orders"])


@app.get("/health")
def health():
    return {"status": "ok"}
