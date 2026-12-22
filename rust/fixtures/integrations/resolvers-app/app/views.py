from app.utils import slugify


def home(request):
    return slugify('Hello')
