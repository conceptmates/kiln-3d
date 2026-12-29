kiln parts add shot1.kiln window_frame w=1.6 h=1.3 --name Window --at 0,1.07,0.85
kiln parts add shot1.kiln table --name Table
kiln parts add shot1.kiln bottle --name Bottle --at -0.1,0.05,0.75
kiln parts add shot1.kiln mug --name Mug --at 0.15,-0.1,0.75
kiln parts add shot1.kiln potted_plant h=0.4 pot=0.08 pot_h=0.12 leaf=0.13 --name Plant --at 0.42,0.12,0.75
echo 'move Cam orbit of=Table by=25' >> shot1.kiln
