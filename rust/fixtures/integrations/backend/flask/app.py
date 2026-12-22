from flask import Flask, Blueprint

app = Flask(__name__)
bp = Blueprint('api', __name__)


@app.route('/health')
def health():
    return 'ok'


@app.route('/users', methods=['GET', 'POST'])
def users():
    return []


@bp.route('/items/<int:item_id>')
def item(item_id):
    return {}


@app.register_blueprint(bp, url_prefix='/api')
def _unused():
    pass


@app.before_request
def load_user():
    pass


@bp.before_app_request
def load_blueprint_user():
    pass


@app.errorhandler(404)
def not_found(error):
    return 'not found', 404
