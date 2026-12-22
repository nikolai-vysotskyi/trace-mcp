from alembic import op
import sqlalchemy as sa


def upgrade():
    op.create_table('users', sa.Column('id', sa.Integer(), primary_key=True))
    op.add_column('users', sa.Column('email', sa.String(120)))
    op.drop_table('legacy_users')


def downgrade():
    op.drop_table('users')
