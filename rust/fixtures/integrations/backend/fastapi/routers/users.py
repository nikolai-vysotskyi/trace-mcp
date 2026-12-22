from fastapi import APIRouter, Depends

router = APIRouter()


@router.get("/items")
def list_items(session=Depends(get_session), user=Depends(get_current_user)):
    return []


@router.post("/items", response_model=UserResponse)
def create_item(user_data: UserCreate, session=Depends(get_session)):
    return {}


@router.get("/items/{item_id}")
def get_item(item_id: int):
    pass
